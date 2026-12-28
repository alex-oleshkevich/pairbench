export const NAME = process.env.PNAME || 'Pairbench';
export const css = `
body{margin:0}
.r{--bg:#f3f5f5;--sf:#ffffff;--ink:#15191b;--mu:#566166;--ln:#dde2e3;--hv:#e9edee;--ac:#0a665f;--on:#ffffff;--acs:#e1f0ee;--wa:#9a4a06;--was:#fdf1e2;--er:#b3261e;--ers:#fcebea;--add:#e3f3e6;--addi:#1c6b34;--del:#fdeaea;--deli:#a3231c;--term:#121617;--termi:#dfe6e7;
font-family:'IBM Plex Sans',system-ui,'Segoe UI',sans-serif;font-size:13px;line-height:1.5;color:var(--ink);background:var(--bg);box-sizing:border-box;display:flex;flex-direction:column;overflow:hidden;position:relative}
.r.dark{--bg:#101415;--sf:#181d1f;--ink:#e8eced;--mu:#9ba8ac;--ln:#2b3336;--hv:#222a2c;--ac:#6cc7ba;--on:#0b1514;--acs:#17332f;--wa:#f0b070;--was:#33261a;--er:#ff9d94;--ers:#3a1f1d;--add:#16301f;--addi:#8fdaa4;--del:#3a1f1f;--deli:#ffaaa3;--term:#0b0e0f}
.r *{box-sizing:border-box}
.r a{color:inherit;text-decoration:none}.r a:hover{color:inherit}
.r a.lk{color:var(--ac);font-weight:500}
.r button{font:inherit;color:inherit;background:none;border:0;padding:0;cursor:pointer;text-align:left}
.r input,.r textarea{font:inherit;color:inherit;background:none;border:0;outline:0;padding:0;width:100%;resize:none}
.r ::placeholder{color:var(--mu);opacity:1}
.r h1,.r h2,.r h3,.r p{margin:0}
.r h1{font-size:17px;line-height:1.25;font-weight:600;letter-spacing:-.01em}
.r h2{font-size:14px;line-height:1.4;font-weight:600}
.r .m{font-family:'IBM Plex Mono',ui-monospace,Menlo,monospace;font-size:12px}
.r .mu{color:var(--mu)}.r .sm{font-size:12px}.r .wa{color:var(--wa)}.r .er{color:var(--er)}.r .b{font-weight:600}
.r .row{display:flex;align-items:center;gap:8px}.r .col{display:flex;flex-direction:column}
.r .g1{flex:1;min-width:0}.r .el{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.r .btn,.r .btn2{display:inline-flex;align-items:center;justify-content:center;gap:6px;height:26px;padding:0 10px;border-radius:5px;font-weight:500;white-space:nowrap}
.r .btn{background:var(--ac);color:var(--on)}.r a.btn:hover{color:var(--on)}
.r .btn2{border:1px solid var(--ln);background:var(--sf)}
.r .ib{display:inline-flex;align-items:center;justify-content:center;width:24px;height:24px;border-radius:4px;color:var(--mu);flex:none}
.r .card{background:var(--sf);border:1px solid var(--ln);border-radius:7px}
.r .dot{width:7px;height:7px;border-radius:50%;background:var(--wa);flex:none}
.r .fld{border:1px solid var(--ln);background:var(--sf);border-radius:5px;height:30px;padding:0 9px;display:flex;align-items:center;gap:8px}
.r label.l{font-size:12px;font-weight:500;display:block;margin-bottom:4px}
/* каркас */
.r input[type=radio]{accent-color:var(--ac);flex:none;height:16px}
.r .snd.off{background:var(--bg);color:var(--mu)}.r .tx{width:24px;height:24px;margin:0 6px 6px -34px;display:inline-flex;align-items:center;justify-content:center;color:var(--mu);z-index:2;border-radius:6px;flex:none}.r .tab.on:has(+ .tx){padding-right:38px}
.r .ttl{height:34px;display:flex;align-items:center;gap:2px;padding:0 6px 0 8px;border-bottom:1px solid var(--ln);flex:none}
.r .ttl>a,.r .ttl>button{height:24px;padding:0 7px;border-radius:4px;display:flex;align-items:center;gap:5px;white-space:nowrap}.r .ttl .ib{width:26px;padding:0;justify-content:center}
.r kbd{font:inherit;font-size:12px;color:var(--mu)}
.r .app{flex:1;min-height:0;display:flex;background:var(--sf)}
.r .side{width:226px;flex:none;background:var(--bg);border-right:1px solid var(--ln);display:flex;flex-direction:column;overflow:hidden;padding:0 6px 6px}
.r .sh{height:34px;display:flex;align-items:center;padding:0 0 0 8px;font-weight:600;flex:none}
.r .pj{height:24px;margin-top:6px;padding:0 8px;display:flex;align-items:center;color:var(--mu);font-size:12px;flex:none}
.r .si{min-height:26px;padding:0 8px 0 6px;border-radius:4px;display:flex;align-items:center;gap:7px;width:100%;flex:none}.r .si.on{background:var(--acs);font-weight:500}.r .si .st{width:8px;display:flex;flex:none}.r .si time{color:var(--mu);font-size:12px;font-weight:400}
.r .run{width:8px;height:8px;border-radius:50%;border:2px solid var(--ac);border-right-color:transparent;flex:none}
.r .stb{height:26px;border-top:1px solid var(--ln);display:flex;align-items:center;gap:2px;padding:0 6px;font-size:12px;color:var(--mu);background:var(--bg);flex:none;white-space:nowrap}
.r .stb a,.r .stb button{height:20px;padding:0 6px;border-radius:4px;display:inline-flex;align-items:center;gap:5px}.r .stb .on{background:var(--acs);color:var(--ac)}.r .stb s{width:1px;height:14px;background:var(--ln);margin:0 5px}
.r .pop{position:absolute;z-index:4;padding:4px;box-shadow:0 8px 24px rgba(16,20,21,.18)}.r .pop .mi{height:26px;padding:0 9px;width:100%;border-radius:4px;display:flex;align-items:center;gap:8px}.r .mi.on{background:var(--acs)}.r .hr{height:1px;background:var(--ln);margin:4px 0}
.r .cnt{background:var(--was);color:var(--wa);font-weight:600;font-size:12px;line-height:18px;min-width:18px;text-align:center;border-radius:9px;padding:0 5px}
.r .split{flex:1;min-height:0;display:flex;background:var(--sf);min-width:0}
.r .ag{width:41%;display:flex;flex-direction:column;min-width:0}
.r .dv{width:1px;background:var(--ln);position:relative;flex:none}
.r .dv:after{content:'';position:absolute;top:50%;left:-2px;width:5px;height:36px;margin-top:-18px;border-radius:3px;background:var(--ln)}
.r .wz{flex:1;min-width:0;display:flex;flex-direction:column}
.r .feed{flex:1;min-height:0;overflow:hidden;padding:14px 16px 8px;display:flex;flex-direction:column;gap:12px}
.r .live{display:flex;align-items:center;gap:8px;color:var(--mu)}.r .live i{width:8px;height:8px;border-radius:50%;background:var(--ac)}.r .live button{color:var(--ink);font-weight:500;padding:1px 8px;border:1px solid var(--ln);border-radius:4px;margin-left:4px;font-size:12px}
.r .me{align-self:flex-end;max-width:84%;background:var(--bg);border-radius:7px;padding:7px 10px}
.r .sum{color:var(--mu);display:flex;align-items:center;gap:4px;font-size:12px}
.r .cmp{margin:0 10px 10px;border:1px solid var(--ln);border-radius:7px;padding:8px 6px 6px 10px;background:var(--sf)}
.r .cmp .row{margin-top:4px}
.r .acc{color:var(--mu);font-size:12px;height:24px;display:inline-flex;align-items:center;gap:3px;padding:0 5px}
.r .snd{width:26px;height:26px;border-radius:5px;background:var(--ac);color:var(--on);display:inline-flex;align-items:center;justify-content:center;flex:none}
.r .wt{height:32px;display:flex;align-items:center;gap:16px;padding:0 12px;border-bottom:1px solid var(--ln);flex:none}
.r .wt a{height:32px;display:flex;align-items:center;gap:7px;color:var(--mu)}
.r .wt a.on{color:var(--ink);font-weight:500;box-shadow:inset 0 -2px 0 var(--ac)}
.r .bar{height:34px;display:flex;align-items:center;gap:6px;padding:0 8px 0 12px;border-bottom:1px solid var(--ln);flex:none}
.r .tree{width:168px;border-right:1px solid var(--ln);padding:6px;flex:none}
.r .tree a{display:flex;align-items:center;gap:6px;height:24px;padding:0 7px;border-radius:4px}
.r .tree a.on{background:var(--acs)}
.r .code{font-family:'IBM Plex Mono',ui-monospace,monospace;font-size:12px;line-height:19px;white-space:pre;overflow:hidden}
.r .code>div{padding:0 10px;display:flex;gap:10px}.r .code i{font-style:normal;color:var(--mu);width:26px;text-align:right;flex:none}
.r .code .a{background:var(--add)}.r .code .a b{color:var(--addi);font-weight:400}.r .code .d{background:var(--del)}.r .code .d b{color:var(--deli);font-weight:400}.r .code b{font-weight:400}
.r .seg{display:inline-flex;background:var(--bg);border-radius:5px;padding:2px}.r .seg a{padding:0 9px;height:20px;display:flex;align-items:center;border-radius:4px;font-size:12px;color:var(--mu)}.r .seg a.on{background:var(--sf);color:var(--ink);font-weight:500;box-shadow:0 0 0 1px var(--ln)}
.r .lst>*{display:flex;align-items:center;gap:10px;min-height:44px;padding:5px 12px;border-bottom:1px solid var(--ln)}.r .lst>*:last-child{border-bottom:0}
.r .ask{border:1px solid var(--wa);background:var(--was);border-radius:7px;padding:11px 12px}
/* настройки */
.r .set{flex:1;min-height:0;display:flex;background:var(--sf)}
.r .snav{width:226px;background:var(--bg);border-right:1px solid var(--ln);padding:6px;flex:none;display:flex;flex-direction:column;gap:1px}.r .snav a{height:26px;display:flex;align-items:center;padding:0 8px;border-radius:4px;color:var(--mu)}.r .snav a.on{background:var(--acs);color:var(--ink);font-weight:500}
.r .sbody{flex:1;min-width:0;padding:18px 24px;display:flex;flex-direction:column;gap:16px;max-width:760px}
/* телефон */
.r.ph{font-size:16px;background:var(--sf)}.r.ph .sm{font-size:14px}.r.ph .m{font-size:14px}.r.ph h1{font-size:24px}.r.ph h2{font-size:16px}.r.ph label.l{font-size:14px}.r.ph .fld{border-radius:10px;padding:0 14px}.r.ph .card,.r.ph .ask{border-radius:12px}.r.ph .me{border-radius:12px;padding:10px 14px}
.r.ph .top{height:56px;display:flex;align-items:center;gap:4px;padding:0 8px;flex:none}.r.ph .ib{width:48px;height:48px;color:var(--ink)}
.r.ph .btn,.r.ph .btn2{height:48px;padding:0 16px;border-radius:10px;font-size:16px}
.r.ph .code{overflow-x:auto}.r.ph .code div{width:max-content;min-width:100%}.r.ph .me{max-width:88%}.r.ph .code{font-size:12.5px;line-height:22px}.r.ph .feed{padding:8px 16px;gap:14px}
.r.ph .cmp{margin:0 10px 12px;padding:8px 6px 6px 14px;border-radius:14px}.r.ph .cmp .row{margin-top:4px}.r.ph .snd{width:48px;height:48px;border-radius:14px}.r.ph .acc{height:48px;font-size:14px}
.r.ph .live button{min-height:44px;padding:0 16px;font-size:15px}.r.ph .wt{height:48px;gap:20px;padding:0 16px}.r.ph .wt a{height:48px}.r.ph .bar{padding:0 6px 0 16px}.r.ph .lst>*{min-height:60px;padding:7px 16px}
.r.ph .sum{font-size:14px;min-height:44px}.r.ph .cmp svg{width:20px;height:20px}
.r.ph .nav{height:60px;border-top:1px solid var(--ln);display:flex;flex:none;background:var(--bg)}.r.ph .nav a{flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:2px;font-size:12px;color:var(--mu)}.r.ph .nav a.on{color:var(--ac);font-weight:500}
/* планшет */
.r.tb{font-size:15px}.r.tb .sm,.r.tb .stb,.r.tb .pj,.r.tb .si time,.r.tb .sum,.r.tb .acc{font-size:13px}.r.tb .ttl{height:52px}.r.tb .ttl>a,.r.tb .ttl>button,.r.tb .ttl .ib{height:48px;min-width:48px}.r.tb .sh{height:48px}.r.tb .ib{width:48px;height:48px}.r.tb .side{width:256px}.r.tb .si{min-height:48px}.r.tb .wt,.r.tb .wt a{height:48px}.r.tb .bar{height:52px}.r.tb .btn,.r.tb .btn2{height:44px;padding:0 14px;border-radius:8px}.r.tb .seg a{height:40px;font-size:13px}.r.tb .tree{display:none}.r.tb .stb{height:48px}.r.tb .stb a,.r.tb .stb button{height:48px;min-width:48px;justify-content:center}.r.tb .stb .on{border-radius:8px}.r.tb .snd{width:44px;height:44px}.r.tb .acc{height:44px}.r.tb .sum{min-height:44px}
`;
const P={chat:'M4 5h16v11H10l-4 4v-4H4z',pr:'M7 9v6M7 4a2.500 2.500 0 100 5 2.500 2.500 0 000-5zM7 15a2.500 2.500 0 100 5 2.500 2.500 0 000-5zM17 15a2.500 2.500 0 100 5 2.500 2.500 0 000-5zM17 15V9a3 3 0 00-3-3h-2',issue:'M12 4a8 8 0 100 16 8 8 0 000-16zM12 11.500v1',docs:'M12 7c-2-2-5-2-8-2v13c3 0 6 0 8 2 2-2 5-2 8-2V5c-3 0-6 0-8 2zM12 7v13',side:'M4 5h16v14H4zM9.500 5v14',branch:'M7 8v8M7 4a2 2 0 100 4 2 2 0 000-4zM7 16a2 2 0 100 4 2 2 0 000-4zM17 5a2 2 0 100 4 2 2 0 000-4zM17 9c0 4-4 4-9 7.500',plus:'M12 5v14M5 12h14',up:'M12 19V5M6 11l6-6 6 6',stop:'M6 6h12v12H6z',gear:'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.500a2.500 2.500 0 100 5 2.500 2.500 0 000-5zM9 14.500a2.500 2.500 0 100 5 2.500 2.500 0 000-5z',clip:'M20 11l-8.5 8.5a5 5 0 01-7-7L13 4a3.3 3.3 0 014.7 4.7l-8.5 8.5a1.7 1.7 0 01-2.4-2.4L14.500 7',x:'M6 6l12 12M18 6L6 18',down:'M12 4v11M7 11l5 5 5-5M5 20h14',chev:'M9 6l6 6-6 6',chevd:'M6 9l6 6 6-6',search:'M11 4a7 7 0 100 14 7 7 0 000-14zM16 16l4.500 4.500',back:'M15 5l-7 7 7 7',ext:'M14 4h6v6M20 4l-9 9M18 14v6H4V6h6',lock:'M6 11h12v9H6zM8.500 11V8a3.500 3.500 0 017 0v3',file:'M6 3h8l4 4v14H6zM14 3v4h4',folder:'M3 6h6l2 2h10v11H3z',check:'M5 12.500l4.500 4.500L19 7.500',reload:'M19 12a7 7 0 11-2-5M19 4v4h-4',link:'M10 14l4-4M8 11l-2 2a3.500 3.500 0 005 5l2-2M16 13l2-2a3.500 3.500 0 00-5-5l-2 2',more:'M6 12h.01M12 12h.01M18 12h.01',min:'M6 12h12',max:'M6 6h12v12H6z',panel:'M4 5h16v14H4zM13 5v14',home:'M4 11l8-7 8 7v9H4z',rotate:'M4 9h16v8H4z',phone:'M8 3h8v18H8zM11 18h2',mic:'M12 4a2.500 2.500 0 00-2.500 2.500v5a2.500 2.500 0 005 0v-5A2.500 2.500 0 0012 4zM6 11.500a6 6 0 0012 0M12 17.500V21',flow:'M4 5h6v5H4zM14 14h6v5h-6zM7 10v6.500h7',play:'M8 5l11 7-11 7z',pick:'M5 4l5 15 2.500-6.500L19 10zM13 13l6 6',split:'M4 5h16v14H4zM12 5v14',fork:'M7 4a2 2 0 100 4 2 2 0 000-4zM17 4a2 2 0 100 4 2 2 0 000-4zM12 16a2 2 0 100 4 2 2 0 000-4zM7 8c0 4 5 3 5 8M17 8c0 4-5 3-5 8'};
export const ic=(n,s=15)=>`<svg aria-hidden="true" width="${s}" height="${s}" viewBox="0 0 24 24" fill="${n==='stop'?'currentColor':'none'}" stroke="currentColor" stroke-width="${n==='more'?3:1.8}" stroke-linecap="round" stroke-linejoin="round"><path d="${P[n]}"></path></svg>`;
export const ib=(n,l,href,z=15)=>href?`<a class="ib" href="${href}.dc.html" aria-label="${l}">${ic(n,z)}</a>`:`<button class="ib" aria-label="${l}">${ic(n,z)}</button>`;
export const page=(title,w,h,body,cls='')=>`<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<title>${title}</title>
<script src="./support.js"></script>
</head>
<body>
<x-dc>
<helmet>
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500&family=IBM+Plex+Sans:wght@400;500;600&display=swap">
<style>${css}</style>
</helmet>
<div class="r ${cls}" style="width: ${w}px; height: ${h}px">
${body}
</div>
</x-dc>
<script type="text/x-dc" data-dc-script data-props='{"$preview":{"width":${w},"height":${h}}}'>
class Component extends DCLogic {
renderVals() { return {}; }
}
</script>
</body>
</html>
`;
