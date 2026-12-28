(async()=>{const w=ms=>new Promise(r=>setTimeout(r,ms)),U='http://localhost:8123',nav=async p=>{const t=Date.now();await run('nav',{input:U+p});await w(400);while(cur.loading&&Date.now()-t<30000)await w(200);await w(1200);INHO.toast(p+' '+(Date.now()-t-1200)+' ms');await w(900)};
await nav('/normal');await nav('/normal2');
await run('back');await w(2000);await run('forward');await w(1500);
await nav('/dosya');await w(1500);downloads();await w(3000);closeAll();
await newTab('',{private:true});await w(500);await nav('/gizli1');await nav('/gizli2');history_();await w(3000);closeAll();
await run('tabClose',{id:S.active});await w(800);
await newTab('',{private:true});await w(500);await nav('/gizli3');await run('tabClose',{id:S.active});await w(800);
await newTab('https://boyle-bir-site-yok-inho.com');await w(4000);
await run('tabSelect',{id:S.tabs[0].id});await w(1500);switcher();await w(4000);closeAll();menu();await w(4000);closeAll();
await run('desktop');await w(1500);await run('find');await w(3000);
await nav('/bitti');})()
