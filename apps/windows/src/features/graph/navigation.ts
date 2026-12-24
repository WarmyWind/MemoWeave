export type Point={x:number;y:number};
const directions:Record<string,{axis:'x'|'y';sign:number}>={ArrowLeft:{axis:'x',sign:-1},ArrowRight:{axis:'x',sign:1},ArrowUp:{axis:'y',sign:-1},ArrowDown:{axis:'y',sign:1}};
export function nextGraphNode(ids:readonly string[],positions:ReadonlyMap<string,Point>,current:string,key:string,list=false):string{
 if(!ids.length)return current;
 if(key==='Home')return ids[0];
 if(key==='End')return ids[ids.length-1];
 const index=Math.max(0,ids.indexOf(current));
 if(list){if(key==='ArrowDown')return ids[Math.min(ids.length-1,index+1)];if(key==='ArrowUp')return ids[Math.max(0,index-1)];return current}
 const direction=directions[key],origin=positions.get(current);
 if(!direction||!origin)return current;
 const candidates=ids.flatMap(id=>{const p=positions.get(id);if(!p||id===current)return[];const along=(p[direction.axis]-origin[direction.axis])*direction.sign,across=Math.abs(p[direction.axis==='x'?'y':'x']-origin[direction.axis==='x'?'y':'x']);return along>1?[{id,along,across}]:[]});
 candidates.sort((a,b)=>a.across-b.across||a.along-b.along||a.id.localeCompare(b.id));
 return candidates[0]?.id??current;
}
