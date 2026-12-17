 const byId=id=>document.getElementById(id);
 const qbSettings=()=>({url:byId('qbUrl').value,username:byId('qbUser').value,
   password:byId('qbPass').value,clear_password:byId('qbClear').checked,
   enabled:byId('qbOn').checked,sync_minutes:Number(byId('qbMinutes').value)});
 const qbAction=(id,fn)=>byId(id).onclick=async e=>{
   const button=e.currentTarget, message=byId('qbMessage');
   button.disabled=true; message.className='e'; message.textContent='Working…';
   try{message.textContent=await fn();message.className='e good';}
   catch(err){message.textContent=err.message;}
   finally{button.disabled=false;}
 };
 qbAction('qbTest',async()=>{
   const data=await post('/api/qbit/test',qbSettings());
   return data.version+' · '+data.torrent_count+' torrents · '+data.announce_count+' hosts';
 });
 qbAction('qbSave',async()=>{
   const result=await post('/api/qbit',qbSettings());
   byId('qbPass').value=''; byId('qbClear').checked=false;
   byId('qbPass').placeholder=result.has_password?'Saved':'';
   keepAsSaved(byId('s-qbit'));byId('qbList').replaceChildren();
   return 'Connection saved';
 });
 qbAction('qbSync',async()=>{
   const result=await post('/api/qbit/sync');
   byId('qbLast').textContent='Synced '+new Date().toLocaleString();
   const rows=await (await fetch('/api/status')).json();
   for(const row of rows){
     const tr=byId('t-'+row.id);
     if(!tr)continue;
     tr.dataset.row=JSON.stringify(row);paint(tr,row);
     if(tr.classList.contains('open')){tr.nextElementSibling.remove();drawer(tr);}
   }
   return result.updated_count+' countdown records updated';
 });
 qbAction('qbFind',async()=>{
   const res=await fetch('/api/qbit/announces'),hosts=await res.json();
   if(!res.ok)throw new Error(hosts.detail);
   const choices=[...tb.querySelectorAll('tr.row')].map(tr=>JSON.parse(tr.dataset.row));
   const list=byId('qbList'); list.replaceChildren();
   for(const h of hosts){
     const card=document.createElement('div'); card.className='qbCard';
     const time=h.last_download?new Date(h.last_download).toLocaleString():'No downloads recorded';
     card.innerHTML='<b>'+hesc(h.announce_host)+'</b><p>'+h.torrent_count+' torrents · '+hesc(time)+'<br>'+hesc(h.last_torrent_name||'')+'</p>';
     if(h.matched_tracker_id){
       card.append('Linked to '+h.matched_tracker_name);
     }else{
       card.innerHTML+='<select aria-label="Link to tracker"><option value="">Create a tracker</option>'+
         choices.map(t=>'<option value="'+hesc(t.id)+'">Link to '+hesc(t.name)+'</option>').join('')+
         '</select><div class="qbFields"><input aria-label="Tracker name" value="'+hesc(h.announce_host)+'">'+
         '<input aria-label="Site URL" placeholder="Site URL (optional)"><input aria-label="Inactivity days" type="number" min="1" value="30">'+
         '<select aria-label="Activity mode"><option>download</option><option>login</option><option>either</option><option>both</option></select></div>'+
         '<button class="lk pri">Add</button><p role="status"></p>';
       const target=card.querySelector('select'),fields=card.querySelector('.qbFields'),btn=card.querySelector('button');
       target.onchange=()=>{fields.hidden=!!target.value;btn.textContent=target.value?'Link':'Add';};
       btn.onclick=async()=>{
         const [name,url,days,mode]=fields.children;
         const item=target.value?{link_tracker_id:target.value}:
           {name:name.value,url:url.value,inactivity_days:Number(days.value),activity_mode:mode.value};
         btn.disabled=true;
         try{
           await post('/api/qbit/import',{entries:[{...item,announce_host:h.announce_host}]});
           sessionStorage.setItem('idl_qbit','1');location.reload();
         }catch(err){card.lastElementChild.textContent=err.message;btn.disabled=false;}
       };
     }
     list.append(card);
   }
   return hosts.length+' hosts found. Sync after linking to read download history.';
 });
 if(sessionStorage.getItem('idl_qbit')){
   sessionStorage.removeItem('idl_qbit');openSheet('qbit');byId('qbFind').click();
 }
