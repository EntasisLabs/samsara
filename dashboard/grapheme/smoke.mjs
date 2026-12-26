// Optional integration check, run from the repository root with Chromium headless shell.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {setTimeout as sleep} from 'node:timers/promises';

const chrome = process.argv[2];
assert(chrome, 'pass the path to chrome-headless-shell');
const out = 'target/history';
const url = 'http://127.0.0.1:8787/';
const files = [1, 2, 3].map(n => `dashboard/samples/job-${n}.json`);
const sample = JSON.parse(readFileSync(files[0]));
const secret = 'REDACTION_SENTINEL';
sample.error = sample.command = sample.progress.history[0].steps[0].log = `/private/${secret}`;
const dir = mkdtempSync(`${out}/smoke-`);
const input = `${dir}/current.json`;
function replace(text) {
  writeFileSync(`${dir}/new`, text);
  renameSync(`${dir}/new`, input);
}

async function get(path, status = 200, options) {
  const response = await fetch(url + path, options);
  assert.equal(response.status, status, path);
  const data = Buffer.from(await response.arrayBuffer());
  assert(!data.includes(secret));
  if (path.endsWith('.wasm')) assert.equal(response.headers.get('content-type'), 'application/wasm');
  return data;
}
async function hash() {
  return createHash('sha256').update(await get('samsara_history_bg.wasm')).digest('hex');
}

async function browser(gpu) {
  replace(JSON.stringify(sample));
  const name = gpu ? 'rndr' : 'html';
  const flags = gpu ? ['--enable-unsafe-swiftshader', '--enable-unsafe-webgpu',
    '--use-angle=swiftshader', '--use-webgpu-adapter=swiftshader'] : ['--disable-gpu', '--disable-webgpu'];
  const child = spawn(chrome, ['--remote-debugging-pipe', ...flags],
    {stdio:['ignore', 'ignore', 'inherit', 'pipe', 'pipe']});
  const pending = new Map();
  let id = 0, buffer = '', sessionId;
  child.stdio[4].setEncoding('utf8').on('data', chunk => {
    const messages = (buffer + chunk).split('\0');
    buffer = messages.pop();
    for (const message of messages) {
      const reply = JSON.parse(message);
      if (reply.method === 'Runtime.exceptionThrown' || reply.method === 'Runtime.consoleAPICalled') console.log(message.slice(0,600));
      pending.get(reply.id)?.(reply);
      pending.delete(reply.id);
    }
  });
  function call(method, params = {}) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(method)), 15000);
      pending.set(++id, reply => {
        clearTimeout(timer);
        if (reply.error) reject(new Error(reply.error.message));
        else resolve(reply.result);
      });
      child.stdio[3].write(JSON.stringify({id, method, params, sessionId}) + '\0');
    });
  }
  async function wait(expression) {
    for (let i = 0; i < 80; i++) {
      if ((await call('Runtime.evaluate', {expression})).result.value) return;
      await sleep(200);
    }
    await capture('timeout');
    throw new Error('Browser timeout: ' + expression);
  }
  async function capture(stage) {
    await sleep(900);
    const {data} = await call('Page.captureScreenshot');
    writeFileSync(`${out}/${name}-${stage}.png`, Buffer.from(data, 'base64'));
    console.log(name, stage);
    return data;
  }
  try {
    const {targetId} = await call('Target.createTarget', {url:'about:blank'});
    ({sessionId} = await call('Target.attachToTarget', {targetId, flatten:true}));
    await call('Emulation.setDeviceMetricsOverride', {width:1400,height:950,deviceScaleFactor:1,mobile:false});
    await call('Runtime.enable');
    await call('Page.navigate', {url});
    const ready = gpu ? `document.querySelector('#graph.gpu') &&
      !!document.querySelector('iframe')?.contentDocument.querySelector('canvas')?.getContext('webgpu')?.getConfiguration()` :
      `!document.querySelector('iframe') && document.body.innerText.includes('WebGPU unavailable') &&
       document.body.innerText.includes('blocked')`;
    await wait(ready);
    const before = await capture('before');
    async function tab(reverse = false) {
      for (const type of ['rawKeyDown','keyUp']) await call('Input.dispatchKeyEvent',
        {type,key:'Tab',code:'Tab',windowsVirtualKeyCode:9,modifiers:reverse ? 8 : 0});
    }
    await tab();
    await wait(`document.activeElement.dataset.run === 'job-1'`);
    await tab();
    await wait(`document.activeElement.dataset.run === 'job-2'`);
    await tab(true);
    await wait(`document.activeElement.dataset.run === 'job-1'`);
    await wait(`document.querySelector('.story').innerText.includes('exited with code 101') &&
      document.querySelector('.story').innerText.includes('both attempts') &&
      document.querySelector('.node strong').checkVisibility({checkOpacity:true})`);
    async function click(selector) {
      const {result} = await call('Runtime.evaluate', {returnByValue:true,expression:`(() => {
        const button = document.querySelector(${JSON.stringify(selector)});
        button.scrollIntoView({block:'nearest',inline:'nearest'});
        const r = button.getBoundingClientRect();
        return {x:r.x+r.width/2,y:r.y+r.height/2};
      })()`});
      for (const type of ['mousePressed','mouseReleased']) {
        await call('Input.dispatchMouseEvent',{...result.value,type,button:'left',clickCount:1});
      }
    }
    const resize = (width,height,deviceScaleFactor=1) => call('Emulation.setDeviceMetricsOverride',
      {width,height,deviceScaleFactor,mobile:false});
    const fits = `document.documentElement.scrollWidth <= innerWidth`;
    await wait(`document.querySelectorAll('#edges path').length === 3 && document.querySelector('.detail:not([hidden])').innerText.includes('409 ms')`);
    await click('.attempt');
    await wait(`document.querySelector('.detail:not([hidden])').innerText.includes('406 ms')`);
    await wait(`document.querySelectorAll('.attempt[aria-expanded=true]').length === 2`);
    await click('.attempt');
    await wait(`document.querySelector('#steps-1').hidden && !document.querySelector('#steps-2').hidden`);
    await click('#help');
    await wait(`!document.querySelector('#guide').hidden`);
    await click('#help');
    await click('#view');
    await click('[data-item="blocked"]');
    await wait(`document.querySelector('[data-job="blocked"]').ariaPressed === 'true'`);
    await click('#view');
    await click('[data-job="blocked"]');
    await wait(`document.querySelector('aside').innerText.includes('No steps to inspect')`);
    await click('.links button');
    await wait(`document.querySelector('.detail:not([hidden])').innerText.includes('Exit 101')`);
    await click('[data-run="job-2"]');
    await click('[data-job="waiting"]');
    await wait(`document.querySelector('aside').innerText.includes('No attempt recorded') && document.querySelector('#edges').childElementCount === 0`);
    await click('[data-run="job-1"]');
    const mounted = gpu ? `!!document.querySelector('#graph.gpu')` : `!document.querySelector('iframe')`;
    await wait(`${mounted} && document.querySelector('.story').innerText.includes('succeeded on retry')`);
    await capture('retry');
    await call('Runtime.evaluate',{expression:`document.querySelector('.attempt').focus()`});
    for (const type of ['rawKeyDown','char','keyUp']) await call('Input.dispatchKeyEvent',{type,key:'Enter',code:'Enter',windowsVirtualKeyCode:13,text:type === 'char' ? String.fromCharCode(13) : ''});
    await wait(`document.querySelector('.detail:not([hidden])').innerText.includes('Exit unavailable')`);
    if (gpu) {
      await click('#toggle');
      await wait(`!document.querySelector('iframe') && document.querySelector('#mode').innerText === 'HTML graph'`);
      await click('#toggle');
      await wait(mounted);
    }
    await resize(390,1350,2);
    await click('[data-job="slow"]');
    await wait(`${fits} && ${mounted}`);
    await capture('narrow-retry');
    await wait(`document.querySelector('.viewport').scrollWidth <= document.querySelector('.viewport').clientWidth`);
    if (gpu) await wait(`document.querySelector('iframe')?.contentDocument.querySelector('canvas')?.width === 336`);
    await call('Runtime.evaluate',{expression:`(() => {
      const picker = document.querySelector('select');
      picker.value = 'job-3';
      picker.dispatchEvent(new Event('change'));
    })()`});
    await wait(`${fits} && (${ready})`);
    await capture('narrow');
    await click('[data-job="audit"]');
    await wait(`document.querySelector('.detail:not([hidden])').innerText.includes('342 ms')`);
    await resize(1400,950);
    await click('[data-job="bad"]');
    await click('.attempt');
    await click('[data-run="job-1"]');
    await wait(`${mounted} && document.querySelectorAll('.attempt[aria-expanded=true]').length === 2`);
    await call('Runtime.evaluate',{expression:`document.querySelector('.attempt').focus()`});
    replace('{');
    assert.equal((await get('history.json', 422)).length, 0);
    await wait(`document.body.innerText.includes('last valid') && (${mounted})`);
    await capture('invalid');
    const refreshed = structuredClone(sample);
    refreshed.progress.history.find(r => r.attempt.id === 'slow').worker = 'REFRESHED-42';
    refreshed.submission.plan.jobs.find(j => j.id === 'audit').id = 'review';
    refreshed.progress.history.find(r => r.attempt.id === 'audit').attempt.id = 'review';
    replace(JSON.stringify(refreshed));
    await wait(`!document.querySelector('#warning').textContent &&
      document.querySelector('main').textContent.includes('REFRESHED-42') && document.querySelector('[data-job=review]') && (${mounted})`);
    await wait(`document.querySelector('.detail:not([hidden])').innerText.includes('Exit unavailable')`);
    await wait(`document.activeElement.dataset.number === '1'`);
    await tab();
    await wait(`document.activeElement.dataset.number === '2'`);
    assert.notEqual(before, await capture('after'));
    if (gpu) {
      await call('Page.navigate', {url:pathToFileURL(`${out}/runtime-static.html`).href});
      await wait(`location.protocol === 'file:' && document.body.innerText.includes('blocked')`);
      await capture('static');
    }
  } finally {
    child.kill();
  }
}

replace(JSON.stringify(sample));
const server = spawn(`${out}/history-server`, [input, ...files.slice(1)], {stdio:['ignore','ignore','pipe']});
try {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.once('exit', () => reject(new Error('server failed')));
    server.stderr.on('data', data => { if (data.includes('Open http')) resolve(); });
  });
  for (const asset of ['', 'app.js', 'canvas', 'canvas.js', 'samsara_history.js']) await get(asset);
  for (const path of ['current.json', 'Cargo.toml', 'history.gr', 'history.json?path=x', '%2fetc%2fpasswd']) await get(path, 404);
  await get('history.json', 405, {method:'POST'});
  const initial = JSON.parse(await get('history.json'));
  assert.equal(initial.caption, '3 runs    /    10 check attempts    /    2 skipped checks');
  const digest = await hash();
  for (const text of [JSON.stringify({...sample,id:'job-2'}), JSON.stringify({...sample,id:'<script>'}), ' '.repeat(2097153)]) {
    replace(text);
    await get('history.json', 422);
  }
  await browser(true);
  await browser(false);
  assert.equal(await hash(), digest);
  console.log('Unchanged WASM SHA-256:', digest);
} finally {
  server.kill();
  rmSync(dir, {recursive:true});
}
