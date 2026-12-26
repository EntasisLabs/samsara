import init, {start} from './samsara_history.js';

const host = window.frameElement;
if (host) {
  const fail = () => host.failed();
  window.addEventListener('unhandledrejection', fail);
  window.addEventListener('error', fail);
  try {
    await init();
    start(JSON.stringify(host.model), Number(host.width), Number(host.height));
  } catch (error) {
    // Some winit runners throw to return control to the browser event loop.
    if (!String(error).includes('control flow')) fail();
  }
}
