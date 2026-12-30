import fs from 'fs';import {S} from './web.mjs';import './more.mjs';import './phone.mjs';import './artifacts.mjs';import {NAME} from './base.mjs';
const T={session:'Сессия',input:'Поле ввода',review:'Ревью, задачи, доки',flow:'Воркфлоу',states:'Состояния',start:'Начало работы',actions:'Действия',settings:'Настройки',tablet:'Планшет',android:'Телефон',desktop:'Десктоп (GPUI)'};
const boards={},order=[],notes={};let y=0;fs.rmSync('project',{recursive:true,force:true});fs.mkdirSync('project');
for(const r of ['session','input','actions','review','flow','states','start','settings','desktop','tablet','android']){const L=S.filter(s=>s.row===r);let x=0;for(const s of L){boards[s.file+'.dc.html']={x,y,w:s.w,h:s.h,title:s.title,is_interactive:true};order.push(s.file+'.dc.html');fs.writeFileSync(`project/${s.file}.dc.html`,s.html);x+=s.w+80}
notes['t-'+r]={x:0,y:y-240,text:T[r],kind:'title1',maxW:Math.max(1280,x-80)};y+=Math.max(...L.map(s=>s.h))+420}
fs.writeFileSync('project/canvas.json',JSON.stringify({v:3,createdOnFiles:{v:1,at:new Date().toISOString()},title:NAME+': мокапы',launch:{view:'canvas'},pages:[],boards,order,notes,designSystems:[]},null,1));
// ссылки
for(const s of S)for(const m of s.html.matchAll(/href="([\w]+)\.dc\.html"/g))if(!boards[m[1]+'.dc.html'])console.log('битая ссылка',s.file,m[1]);
console.log(S.length,'экранов');
