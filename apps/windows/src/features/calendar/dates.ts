export type CivilMonth={year:number;month:number};
export function iso(year:number,month:number,day:number){return `${year.toString().padStart(4,'0')}-${month.toString().padStart(2,'0')}-${day.toString().padStart(2,'0')}`}
export function parseCivil(value:string){const [year,month,day]=value.split('-').map(Number);return{year,month,day}}
export function monthDays(year:number,month:number){return new Date(Date.UTC(year,month,0)).getUTCDate()}
export function monthCells(year:number,month:number):(string|null)[]{
 const first=(new Date(Date.UTC(year,month-1,1)).getUTCDay()+6)%7;
 const days=monthDays(year,month),size=Math.ceil((first+days)/7)*7;
 return Array.from({length:size},(_,i)=>i<first||i>=first+days?null:iso(year,month,i-first+1));
}
export function shiftMonth({year,month}:CivilMonth,delta:number):CivilMonth {const date=new Date(Date.UTC(year,month-1+delta,1));return{year:date.getUTCFullYear(),month:date.getUTCMonth()+1}}
export function shiftDay(value:string,delta:number){const d=parseCivil(value);const date=new Date(Date.UTC(d.year,d.month-1,d.day+delta));return iso(date.getUTCFullYear(),date.getUTCMonth()+1,date.getUTCDate())}
