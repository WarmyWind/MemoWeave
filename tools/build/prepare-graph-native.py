"""Create a separate real-capture graph/notice regression, retaining the old phase."""
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
p=ROOT/'evals/modules/UIW/captured-work-native.cjs'
s=p.read_text(encoding='utf8').replace('captured-work-native','graph-notice-native').replace('19262','19263')
marker=" fs.writeFileSync(path.join(out,'graph-notice-native.json')"
assert marker in s
checks='''
 await check('real source graph renders current observations and image references in the third navigation entry',async()=>{
   const v=await invoke({kind:'get_memory_graph',event:null,after:null});assert(v.ok);assert(v.value.graph.nodes.some(n=>n.kind==='observation'));assert(v.value.graph.nodes.some(n=>n.kind==='image'));assert(v.value.graph.edges.every(e=>e.evidence_key));
   await page.getByRole('button',{name:'图谱',exact:true}).click();await page.locator('.graph-node').first().waitFor();assert.equal(await page.locator('nav[aria-label="主导航"] button').count(),3);
   const first=page.locator('.graph-node.observation').first();await first.click();await page.getByRole('button',{name:'查看原话与来源',exact:true}).waitFor();await page.getByRole('button',{name:'放大图谱',exact:true}).click();assert((await page.getByRole('button',{name:'重置图谱缩放',exact:true}).innerText()).includes('115'));await page.screenshot({path:path.join(out,'graph-notice-native-graph.png')});
   await page.getByRole('button',{name:'查看原话与来源',exact:true}).click();await page.getByRole('region',{name:'采集片段原文',exact:true}).waitFor();assert((await page.locator('.observation-pane blockquote').allTextContents()).join('').includes('预算'));
 });
 await check('actual local work appears in the bottom-right notification center and read state changes in Core',async()=>{
   const v=await invoke({kind:'get_notifications'});assert(v.ok&&v.value.snapshot.items.some(n=>n.category==='memory'&&n.state==='completed'));
   const controls=await page.locator('.source-controls').boundingBox(),bell=await page.locator('.notification-bell').boundingBox();assert(controls.x<bell.x&&Math.abs(controls.y-bell.y)<20);
   await page.locator('.notification-bell').click();await page.getByRole('region',{name:'通知中心',exact:true}).waitFor();assert((await page.locator('.notification-center').innerText()).includes('记忆整理'));await page.getByRole('button',{name:'标为已读',exact:true}).first().click();await page.screenshot({path:path.join(out,'graph-notice-native-notifications.png')});await page.keyboard.press('Escape');assert.equal(await page.locator('.notification-center').count(),0);
 });
 await check('revoking memory removes the current graph and its source labels',async()=>{
   await page.getByRole('button',{name:'图谱',exact:true}).click();await page.locator('.graph-node').first().waitFor();const settings=(await invoke({kind:'get_memory_settings'})).value.settings;assert((await invoke({kind:'set_memory_settings',enabled:false,expected_policy:settings.policy_revision})).ok);
   await page.waitForFunction(()=>document.querySelectorAll('.graph-node').length===0,{},{timeout:6000});assert(!(await invoke({kind:'get_memory_graph',event:null,after:null})).ok);assert.deepEqual(errors,[]);
 });
'''
s=s.replace(marker,checks+marker)
(ROOT/'evals/modules/UIW/graph-notice-native.cjs').write_text(s,encoding='utf8')
