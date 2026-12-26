const $ = selector => document.querySelector(selector);
const warning = $('#warning'), mode = $('#mode'), toggle = $('#toggle'), graph = $('#graph');
const port = $('.viewport'), picker = $('#picker select');
const narrow = matchMedia('(max-width:925px)');
const portrait = matchMedia('(max-width:540px)');
const selections = new Map();
let current, run, job, frame, textOnly = false;
const latest = j => j.attempts.at(-1);
const state = j => j.skipped ? 'Skipped' : latest(j)?.state ?? 'No attempt';
const failed = s => ['Failed','TimedOut','DeadLetter'].includes(s);
const display = s => ({Cancelled:'Canceled', DeadLetter:'Dead-lettered', TimedOut:'Timed out'})[s] ?? s;
const palette = s => failed(s) ? ['#ff9388','#432928'] : s === 'Succeeded' ? ['#69d9ab','#17382d'] :
  s === 'Interrupted' ? ['#ffcb7f','#403322'] : ['Running','Enqueued','Leased'].includes(s) ?
  ['#96d3ff','#203544'] : ['#b2bfc9','#30373c'];
const count = (n, label) => `${n} ${label}${n === 1 ? '' : 's'}`;
const find = (items, id) => items.find(x => x.id === id);
const ns = 'http://www.w3.org/2000/svg';
function add(parent, tag, text = '', cls = '') {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = cls;
  parent.append(node);
  return node;
}
function tint(node,s) {
  const [ink,well] = palette(s);
  node.style.setProperty('--ink',ink);
  node.style.setProperty('--tint',well);
}
function icon(parent, s, circle = true) {
  const svg = document.createElementNS(ns,'svg');
  svg.setAttribute('viewBox','0 0 24 24');
  svg.setAttribute('class','icon');
  svg.ariaHidden = 'true';
  const path = document.createElementNS(ns,'path');
  const shape = failed(s) ? 'M8.5 8.5l7 7m0-7-7 7' : ({
    Succeeded:'M7 12l3.5 3.5L17 9', Skipped:'M7 12h10', Interrupted:'M12 7v6m0 3v.2',
    Canceled:'M5 5l14 14', down:'M6 9l6 6 6-6', left:'M15 6l-6 6 6 6', right:'M9 6l6 6-6 6'
  })[display(s)] ?? 'M12 7v5l3 2';
  path.setAttribute('d',(circle ? 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0' : '')+shape);
  svg.append(path);
  parent.append(svg);
}
function badge(row,s) {
  const label = add(row,'span','','status push');
  tint(label,s);
  icon(label,s);
  label.append(display(s));
}
function breakdown(card) {
  const totals = new Map();
  for (const j of card.jobs) {
    const name = state(j) === 'No attempt' ? 'unattempted' : display(state(j)).toLowerCase();
    totals.set(name,(totals.get(name) ?? 0)+1);
  }
  return [...totals].map(([name,n]) => n+' '+name).join(' · ');
}
function describe(parent,card,compact = false) {
  const row = add(parent,'span','','line');
  add(row,'span',card.id,'id').title = card.id;
  badge(row,card.result);
  if (compact) icon(row,'down',false);
  add(parent,'span',breakdown(card),'sub');
}
picker.onchange = () => selectRun(find(current.cards,picker.value));
function overview() {
  const focused = document.activeElement.dataset;
  $('main').hidden = false;
  const jobs = current.cards.flatMap(c => c.jobs);
  $('.stats').textContent = [count(current.cards.length,'run'),count(jobs.length,'job'),
    count(jobs.flatMap(j => j.attempts).length,'attempt')].join(' · ');
  $('main').classList.toggle('many',current.cards.length > 4);
  $('#runs').replaceChildren();
  picker.replaceChildren();
  for (const id of selections.keys()) if (!find(current.cards,id)) selections.delete(id);
  for (const card of current.cards) {
    const btn = add($('#runs'),'button');
    btn.dataset.run = card.id;
    describe(btn,card);
    btn.title = [card.id,count(card.jobs.length,'job'),count(card.jobs.flatMap(j => j.attempts).length,'attempt')].join(' · ');
    btn.onclick = () => { if (run !== card) selectRun(card); };
    picker.add(new Option(`${card.id} · ${display(card.result)}`,card.id));
  }
  const keep = find(current.cards,run?.id);
  selectRun(keep ?? current.cards.find(c => failed(c.result)) ?? current.cards[0]);
  for (const key of ['run','job','number','link','item']) {
    if (!focused[key]) continue;
    const match = [...document.querySelectorAll(`button[data-${key}]`)].find(b => b.dataset[key] === focused[key]);
    match?.focus({preventScroll:true});
  }
}

// Longest path puts every prerequisite before its dependents, independent of plan order.
function layout(jobs) {
  const depths = new Map();
  function depth(j) {
    if (!depths.has(j)) depths.set(j, Math.max(0,...j.needs.map(id => 1+depth(find(jobs,id)))));
    return depths.get(j);
  }
  const stages = Array.from({length:1+Math.max(...jobs.map(depth))},(_,i) => jobs.filter(j => depth(j) === i));
  // A single topological column on phones leaves both gutters free for arrows.
  const vertical = portrait.matches;
  const levels = vertical ? [stages.flat()] : stages;
  const width = levels.length*252-84, height = Math.max(...levels.map(l => l.length))*92-20;
  const positions = new Map();
  levels.forEach((level,i) => level.forEach((j,k) => positions.set(j.id,{
    depth:depth(j),x:i*252,y:(height-(level.length*92-20))/2+k*92
  })));
  const columns = levels.map((level,i) => ({keyId:`stage${i}`,jobs:level.map(j => ({
    id:j.id,attempt:retryLabel(j),tint:palette(state(j))[1]
  }))}));
  return {width,height,positions,columns,vertical};
}
function connector(from,to,vertical) {
  const y = from.y+36, v = to.y+36;
  if (vertical) {
    // Alternate sides by stage so chains can be followed through a branch.
    const side = from.depth % 2 ? 1 : -1;
    const x = side === 1 ? 168 : 0;
    const lane = side*(24 + (from.y/92 % 3)*7);
    return `M${x} ${y} h${lane-side*10} q${side*10} 0 ${side*10} 10
      V${v-10} q0 10 ${-side*10} 10 H${x+side*4}
      m${side*5} -5 l${-side*5} 5 ${side*5} 5`;
  }
  const x = from.x+168, u = to.x;
  // Bypass intermediate columns using the gutter above the first row.
  const route = u-x === 84 ? `C${x+48} ${y} ${u-48} ${v} ${u-5} ${v}` :
    `H${x+26} V-14 H${u-26} V${v} H${u-5}`;
  return `M${x} ${y} ${route} M${u-10} ${v-5} l5 5 -5 5`;
}
function edges({width,height,positions,vertical}) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg','svg');
  svg.id = 'edges';
  svg.ariaHidden = 'true';
  svg.setAttribute('width',width);
  svg.setAttribute('height',height);
  svg.style.overflow = 'visible';
  graph.append(svg);
  for (const j of run.jobs) for (const id of j.needs) {
    const path = document.createElementNS(ns,'path');
    path.setAttribute('d',connector(positions.get(id),positions.get(j.id),vertical));
    path.setAttribute('fill','none');
    path.setAttribute('stroke-width','2');
    path.dataset.from = id;
    path.dataset.to = j.id;
    svg.append(path);
  }
}
function retryLabel(j) {
  const number = latest(j)?.number;
  return number > 1 && number < 1000 ? '#'+number : '';
}
function selectRun(card) {
  const previous = run;
  run = card;
  for (const btn of $('#runs').children) btn.ariaPressed = String(btn.dataset.run === run.id);
  picker.value = run.id;
  picker.title = run.id;
  $('#choice').replaceChildren();
  describe($('#choice'),run,true);
  // Polling another file shouldn't interrupt the renderer or an open attempt.
  if (JSON.stringify(previous) === JSON.stringify(run)) return;
  const saved = selections.get(run.id);
  const target = find(run.jobs,saved?.id) ?? run.jobs.find(j => failed(state(j))) ??
    run.jobs.find(j => j.attempts.length > 1) ?? run.jobs[0];
  drawGraph();
  selectJob(target,previous?.id === run.id && job?.id === target.id);
}
function drawGraph() {
  const plan = layout(run.jobs);
  port.ariaLabel = 'Job dependencies, '+(plan.vertical ? 'top to bottom' : 'left to right');
  $('#total').textContent = count(run.jobs.length,'job');
  graph.replaceChildren();
  $('#list').replaceChildren();
  graph.style.width = plan.width+'px';
  graph.style.height = plan.height+'px';
  edges(plan);
  for (const [id,{x,y}] of plan.positions) {
    const j = find(run.jobs,id);
    const btn = add(graph,'button','','node');
    btn.dataset.job = id;
    btn.style.cssText = `width:168px;height:72px;left:${x}px;top:${y}px`;
    tint(btn,state(j));
    icon(btn,state(j),false);
    add(btn,'strong',id);
    add(btn,'span',display(state(j)));
    if (retryLabel(j)) add(btn,'small',retryLabel(j));
    btn.title = `${id} · ${display(state(j))}${j.needs.length ? ' · Needs '+j.needs.join(', ') : ''}`;
    const item = add($('#list'),'button','','line');
    item.dataset.item = id;
    add(item,'code',id,'id');
    badge(item,state(j));
    if (j.needs.length) add(item,'span','Needs '+j.needs.join(', '),'muted');
    btn.onclick = item.onclick = () => {
      if (job !== j) selectJob(j);
      if (narrow.matches) {
        $('.story').focus({preventScroll:true});
        $('.story').scrollIntoView({block:'start'});
      }
    };
  }
  render(plan);
}

function story() {
  const box = $('.story'), last = latest(job), first = job.attempts[0];
  box.replaceChildren();
  tint(box,state(job));
  icon(box,state(job));
  const body = add(box,'div');
  const title = add(body,'h2');
  const note = add(body,'p');
  title.textContent = job.id+' · '+display(state(job));
  if (!last) {
    note.textContent = job.skipped ? 'The snapshot marks this job as skipped.' : 'No attempt was recorded for this planned job.';
    return;
  }
  const exit = last.steps.find(s => s.exit !== null && s.exit !== 0);
  const repeated = first !== last && exit && job.attempts.every(a =>
    failed(a.state) && a.steps.some(s => s.check === exit.check && s.exit === exit.exit));
  if (failed(last.state) && last.number === job.limit) {
    title.textContent = job.id + (last.number === 1 ? ' failed' : ' ran out of retries');
  } else if (last.number > 1 && last.state === 'Succeeded') {
    title.textContent = job.id+' succeeded on retry';
  }
  if (repeated) {
    title.replaceChildren();
    add(title,'code',exit.check);
    title.append(' exited with code ');
    add(title,'code',exit.exit,'exit');
    note.append('Job ');
    add(note,'code',job.id);
    note.append(job.attempts.length === 2 ? ' failed on both attempts.' :
      ` failed on all ${job.attempts.length} recorded attempts.`);
    if (last.number === job.limit) note.append(' No retries left.');
  } else if (exit) {
    add(note,'code',exit.check);
    note.append(' exited with code ');
    add(note,'code',exit.exit,'exit');
    note.append(` on attempt #${last.number}.`);
  } else if (first !== last) {
    note.append(`#${first.number} ${display(first.state).toLowerCase()} on `);
    add(note,'code',first.worker);
    note.append(`. #${last.number} ${display(last.state).toLowerCase()} on `);
    add(note,'code',last.worker);
    note.append('.');
  } else {
    note.append(`Attempt ${last.number} of ${job.limit} on `);
    add(note,'code',last.worker);
    note.append('.');
  }
}
function centerSelection() {
  const btn = $('.node[aria-pressed=true]');
  if (!btn || port.hidden) return;
  const a = btn.getBoundingClientRect(), b = port.getBoundingClientRect();
  port.scrollBy(a.left-b.left+(a.width-b.width)/2,a.top-b.top+(a.height-b.height)/2);
  panControls();
}
function highlight(j) {
  for (const btn of graph.querySelectorAll('button')) btn.ariaPressed = String(btn.dataset.job === j.id);
  for (const item of $('#list').children) item.ariaPressed = String(item.dataset.item === j.id);
  for (const path of graph.querySelectorAll('path')) {
    path.classList.toggle('connected',[path.dataset.from,path.dataset.to].includes(j.id));
  }
}
function selectJob(j, keepPosition = false) {
  job = j;
  highlight(job);
  story();
  const panel = $('#inspector');
  panel.replaceChildren();
  const info = add(panel,'div','','job');
  const row = add(info,'div','','line');
  add(row,'h3',job.id,'id');
  badge(row,state(job));
  for (const [label,ids] of [['Needs',job.needs],['Feeds',run.jobs.filter(n => n.needs.includes(j.id)).map(n => n.id)]]) {
    if (!ids.length) continue;
    const links = add(info,'div',label,'links');
    for (const id of ids) {
      const link = add(links,'button',id);
      link.dataset.link = id;
      link.onclick = () => {
        selectJob(find(run.jobs,id));
        const focus = narrow.matches ? $('.story') : port.hidden ? $('#list [aria-pressed=true]') : $('.node[aria-pressed=true]');
        focus.focus();
      };
    }
  }
  const n = job.attempts.length;
  $('#budget').textContent = `${n} recorded · ${job.limit} max`;
  const saved = selections.get(run.id);
  const remembered = saved?.id === job.id ? saved.open : null;
  const open = new Set(job.attempts.filter(a => remembered?.has(a.number)).map(a => a.number));
  // Preserve a deliberately collapsed set, but open the first newly recorded attempt.
  const collapsed = saved?.hadAttempts && remembered?.size === 0;
  if (n && !open.size && !collapsed) open.add(latest(job).number);
  selections.set(run.id,{id:job.id,open,hadAttempts:n > 0});
  if (!n) add(panel,'p',job.skipped ? 'Skipped · No steps to inspect.' : 'No attempt recorded.','empty');
  for (const a of job.attempts) {
    const entry = add(panel,'div','','entry');
    const btn = add(entry,'button','','attempt');
    btn.dataset.number = a.number;
    add(btn,'b','Attempt #'+a.number);
    badge(btn,a.state);
    add(btn,'code','Worker '+a.worker);
    icon(btn,'down',false);
    const detail = add(entry,'div','','detail');
    detail.id = 'steps-'+a.number;
    btn.setAttribute('aria-controls',detail.id);
    const expand = () => {
      detail.hidden = !open.has(a.number);
      btn.setAttribute('aria-expanded',String(!detail.hidden));
    };
    expand();
    btn.onclick = () => {
      if (open.has(a.number)) open.delete(a.number);
      else open.add(a.number);
      expand();
    };
    if (!a.steps.length) add(detail,'p','No steps recorded.');
    for (const s of a.steps) {
      const wide = s.check.length > 12 || String(s.ms).length > 7 || String(s.exit).length > 6;
      const step = add(detail,'div','',wide ? 'step long' : 'step');
      add(step,'code',s.check);
      add(step,'b',s.exit === null ? 'Exit unavailable' : 'Exit '+s.exit);
      tint(step,s.exit === null ? '' : s.exit ? 'Failed' : 'Succeeded');
      add(step,'span',s.ms+' ms','muted');
    }
  }
  if (!keepPosition) centerSelection();
}

$('#help').onclick = () => {
  $('#guide').hidden = !$('#guide').hidden;
  $('#help').setAttribute('aria-expanded',String(!$('#guide').hidden));
};
const listIcon = $('#view svg');
const graphIcon = $('#map-icon').cloneNode(true);
graphIcon.removeAttribute('id');
$('#view').onclick = () => {
  port.hidden = !port.hidden;
  $('#list').hidden = !port.hidden;
  $('.graph-foot').hidden = port.hidden;
  $('#view svg').replaceWith(port.hidden ? graphIcon : listIcon);
  $('#view span').textContent = port.hidden ? 'Graph' : 'List';
  $('#view').ariaLabel = port.hidden ? 'Show dependency graph' : 'Show dependency list';
  if (port.hidden) $('#list [aria-pressed=true]').scrollIntoView({block:'nearest'});
  else centerSelection();
};
const [left,right] = $('#pan').children;
icon(left,'left',false);
icon(right,'right',false);
left.onclick = () => port.scrollBy(-252,0);
right.onclick = () => port.scrollBy(252,0);
function panControls() {
  $('#pan').hidden = port.scrollWidth <= port.clientWidth;
  left.disabled = port.scrollLeft < 1;
  right.disabled = port.scrollLeft+port.clientWidth >= port.scrollWidth-1;
}
function orderPanels() {
  const workspace = $('.workspace');
  const first = narrow.matches ? $('aside') : $('article');
  if (workspace.firstElementChild !== first) workspace.prepend(first);
}
orderPanels();
narrow.addEventListener('change',orderPanels);
portrait.addEventListener('change',() => {
  if (!run) return;
  drawGraph();
  highlight(job);
  centerSelection();
});
port.onscroll = panControls;
new ResizeObserver(centerSelection).observe(port);

// The iframe owns a winit loop. Keep all controls and essential text in the
// parent so they're usable before startup and after a lost graphics device.
let generation = 0;
async function render({width,height,columns}) {
  const ticket = ++generation;
  frame?.parentElement?.remove();
  frame = null;
  graph.classList.remove('gpu');
  toggle.hidden = !textOnly;
  if (textOnly) return mode.textContent = 'HTML graph';
  // rndr uses the frame dimensions as backing pixels. Scale the entire
  // frame back to the logical graph size to match the SVG and hit targets.
  const scale = devicePixelRatio;
  const w = Math.round(width*scale), h = Math.round(height*scale);
  if (Math.max(w,h) > 4096) {
    mode.textContent = 'HTML · graph exceeds canvas limits';
    return;
  }
  mode.textContent = 'HTML · starting renderer…';
  const adapter = await navigator.gpu?.requestAdapter().catch(() => null);
  if (ticket !== generation) return;
  if (!adapter) return mode.textContent = 'HTML · WebGPU unavailable';
  const layer = add(graph,'div','','paint');
  const view = document.createElement('iframe');
  frame = view;
  Object.assign(view,{width:w,height:h,model:{columns},src:'/canvas',title:'Grapheme dependency graph',tabIndex:-1,ariaHidden:'true'});
  view.style.transform = 'scale('+1/scale+')';
  view.failed = () => {
    if (frame !== view) return;
    layer.remove();
    frame = null;
    graph.classList.remove('gpu');
    toggle.hidden = true;
    mode.textContent = 'HTML · renderer unavailable';
  };
  layer.append(view);
  const deadline = performance.now()+8000;
  function check() {
    if (frame !== view) return;
    const c = view.contentDocument?.querySelector('canvas');
    if (c?.width === w && c.height === h && c.getContext('webgpu')?.getConfiguration?.()) {
      graph.classList.add('gpu');
      toggle.hidden = false;
      mode.textContent = 'Grapheme / rndr';
    } else if (performance.now() > deadline) view.failed();
    else setTimeout(check,150);
  }
  check();
}
toggle.onclick = () => {
  textOnly = !textOnly;
  toggle.textContent = textOnly ? 'Try rndr' : 'Show HTML';
  render(layout(run.jobs));
};
let density = devicePixelRatio;
window.addEventListener('resize',() => {
  if (run && density !== devicePixelRatio) {
    density = devicePixelRatio;
    render(layout(run.jobs));
  }
});

let lastRead;
async function poll() {
  let invalid = false;
  try {
    const response = await fetch('/history.json', {cache:'no-store',signal:AbortSignal.timeout(5000)});
    invalid = response.status === 422;
    if (!response.ok) throw new Error();
    const next = await response.json();
    if (JSON.stringify(next) !== JSON.stringify(current)) {
      current = next;
      overview();
    }
    warning.textContent = '';
    lastRead = new Date().toLocaleTimeString([], {hour12:false});
    $('#source').style.setProperty('--dot','#69d9ab');
    $('#time').textContent = 'Last read '+lastRead;
  } catch {
    $('#source').style.setProperty('--dot','#ffcb7f');
    $('#time').textContent = 'Retrying · 2s';
    const problem = invalid ? 'Snapshot rejected. Check the saved files.' : 'Connection lost. Check the local server.';
    const message = problem + (lastRead ? ' Showing last valid data from '+lastRead+'.' : '') + ' Retrying every 2s.';
    if (warning.textContent !== message) warning.textContent = message;
  } finally {
    setTimeout(poll,2000);
  }
}
poll();
