 const qbSettings=()=>({url:byId('qbUrl').value,username:byId('qbUser').value,
   password:byId('qbPass').value,clear_password:byId('qbClear').checked,
   ignore_zero_downloaded:byId('qbZero').checked,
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
   keepAsSaved(byId('s-qbit'));byId('qbList').replaceChildren();qbSuggestions.clear();qbCount();
   return 'Connection saved';
 });
 async function qbSync(){
   const result=await post('/api/qbit/sync').finally(refreshRows);
   byId('qbLast').textContent='Synced '+new Date().toLocaleString();
   return result.updated_count+' countdown records updated';
 }
 qbAction('qbSync',qbSync);
 const qbSuggestions=new Map();
 function qbCount(){
   const btn=byId('qbSuggested');
   btn.hidden=!qbSuggestions.size;
   btn.textContent='Link '+qbSuggestions.size+' suggested';
 }
 async function qbImport(items){
   const result=await post('/api/qbit/import',{entries:items.map(i=>i.entry)});
   let added=0;
   for(const {card,entry,name} of items){
     card.querySelectorAll('select,.qbFields,button,[role=status]').forEach(el=>el.remove());
     card.append('Linked to '+name);
     qbSuggestions.delete(card);
     if(!entry.link_tracker_id){
       const id=result.added[added++];
       byId('qbList').querySelectorAll('.qbCard > select').forEach(sel=>sel.add(new Option('Link to '+name,id)));
     }
   }
   qbCount();
   try{return await qbSync();}
   catch(e){throw new Error('Saved. '+e.message);}
 }
 qbAction('qbSuggested',()=>qbImport([...qbSuggestions.values()]));
 qbAction('qbFind',async()=>{
   const res=await fetch('/api/qbit/announces'),hosts=await res.json();
   if(!res.ok)throw new Error(hosts.detail);
   const choices=[...tb.querySelectorAll('tr.row')].map(tr=>JSON.parse(tr.dataset.row));
   const list=byId('qbList'); list.replaceChildren();qbSuggestions.clear();qbCount();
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
       target.onchange=()=>{
         fields.hidden=!!target.value;btn.textContent=target.value?'Link':'Add';
         if(target.value&&target.value===h.suggested_tracker_id){
           qbSuggestions.set(card,{card,name:h.suggested_tracker_name,entry:{link_tracker_id:target.value,announce_host:h.announce_host}});
         }else qbSuggestions.delete(card);
         qbCount();
       };
       if(h.suggested_tracker_id){target.value=h.suggested_tracker_id;target.onchange();}
       btn.onclick=async()=>{
         const [name,url,days,mode]=fields.children;
         const item=target.value?{link_tracker_id:target.value}:
           {name:name.value,url:url.value,inactivity_days:Number(days.value),activity_mode:mode.value};
         btn.disabled=true;
         try{
           const label=target.value?JSON.parse(byId('t-'+target.value).dataset.row).name:name.value.trim();
           byId('qbMessage').textContent=await qbImport([{card,name:label,entry:{...item,announce_host:h.announce_host}}]);
         }catch(err){
           const status=card.querySelector('[role=status]')||byId('qbMessage');
           status.className='e bad';status.textContent=err.message;btn.disabled=false;
         }
       };
     }
     list.append(card);
   }
   return hosts.length+' hosts found';
 });
