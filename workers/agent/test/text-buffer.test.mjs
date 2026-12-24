import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createTextBuffer} from '../text-buffer.mjs';
const pause=ms=>new Promise(r=>setTimeout(r,ms));
test('adjacent UTF8 text is exact and tool/terminal flush makes it visible before later events',()=>{
 const events=[],buffer=createTextBuffer(t=>events.push({kind:'text',text:t}));
 for(const text of ['真实',' UTF8 ','工作','🙂'])buffer.write(text);
 buffer.flush();events.push({kind:'tool'});buffer.clear();
 assert.deepEqual(events,[{kind:'text',text:'真实 UTF8 工作🙂'},{kind:'tool'}]);
});
test('a quiet stream produces bounded-delay text; cancellation prevents delayed or next-turn emissions',async()=>{
 const events=[],old=createTextBuffer(t=>events.push(t));old.write('visible');await pause(180);assert.deepEqual(events,['visible']);
 old.write('discard-on-cancel');old.clear();const next=createTextBuffer(t=>events.push(t));next.write('next turn');next.flush();next.clear();
 old.write('late old delta');old.flush();await pause(180);assert.deepEqual(events,['visible','next turn']);
});
