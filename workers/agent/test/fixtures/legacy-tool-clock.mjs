// Explicit test clock: advance only the legacy host's independent 60s timer.
// SDK/network timers and the existing whole-run deadline keep their real clock.
const schedule=globalThis.setTimeout;
globalThis.setTimeout=(callback,delay,...args)=>{
 const caller=new Error().stack?.split('\n')[2]||'';
 return schedule(callback,delay===60000&&caller.includes('/host.mjs:')?5:delay,...args);
};
