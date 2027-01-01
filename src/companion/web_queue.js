// Pages beyond the first are fetched on demand. Every mutation goes back with
// the exact row key and, for Steer, the turn that was on screen at the tap.
const queueSignature=c=>JSON.stringify([c.queued,c.steer_turn,c.queue_paused,c.steer,c.queue_rows]);
function queuedFiles(r,edit){
  return r.files.map((file,index)=>{
    if(edit&&!edit.keep.includes(index))return "";
    const id=file.image||file.upload;
    const ref=id?{message:r.index,index,id,queue_key:r.key}:null;
    const card=fileCard(file.name,ref,!!file.image);
    return edit?row(g(card)+icon("remove-kept","X","Remove "+file.name,"",index)) : card;
  }).join("");
}
function queueSheet(m,c,panel){
  const disabled=m.busy||!connected;
  const error=m.error?'<p class="error" role="alert">'+esc(m.error)+'</p>':"";
  if(m.edit){
    const {row:r,added}=m.edit;
    // renderSheet initializes the value on entry and after returning from a preview.
    const body='<textarea id="edit-text" aria-label="Edit queued prompt" dir="auto" rows="4"'+
      (m.busy?" readonly":"")+'></textarea>'+
      queuedFiles(r,m.edit)+localFiles(added,true)+
      B("queue-add",i("PLUS")+"File or image","chip blue","","",disabled)+error;
    return panel("Edit #"+(r.index+1),body,B("queue-save",m.busy?'<span id="progress">Saving…</span>':"Save","blue save","","",disabled));
  }
  if(m.start&&m.signature!==queueSignature(c)){m.start=0;m.page=null;}
  const rows=m.start?m.page:c.queue_rows;
  const body=rows.map(r=>{
    const id=r.key;
    const steer=r.pending?sub("Steering…"):r.steer?B("queue-steer",i("ARROWS_SPLIT")+"Steer","chip blue",id,"Steer #"+(r.index+1),disabled):"";
    const edit=r.edit?B("queue-read",i("PENCIL_SIMPLE"),"ic",id,"Edit queued prompt",disabled):"";
    const remove=r.remove?B("queue-remove",i("X"),"ic",id,"Remove from queue",disabled):"";
    return '<section class="queued"><span class="mono">'+(r.index+1)+'</span>'+g(
      '<div class="queued-text" dir="auto">'+esc(r.text)+'</div>'+queuedFiles(r)+
      (r.file_count>r.files.length?sub(r.file_count+" files"):"")+row(steer+gap+edit+remove,"queue-actions"))+'</section>';
  }).join("");
  const pager=c.queued>10?row(B("queue-list",i("CARET_LEFT"),"ic",m.start-10,"Previous messages",disabled||!m.start)+
    sub((m.start+1)+"–"+(m.start+rows.length)+" of "+c.queued)+
    B("queue-list",i("CARET_RIGHT"),"ic",m.start+10,"Next messages",disabled||m.start+10>=c.queued),"pager"):"";
  return panel((c.queue_paused?"Paused":"Queue")+" · "+c.queued,error+(body||sub("Queue empty"))+pager,
    c.resume_queue?B("resume-queue","Resume queue","blue save",c.resume_queue,"",disabled):"");
}
async function queueAction(m,p,op,id){
  if(m?.type!=="queue"||m.busy||!connected||!p?.chat||p.read_only||p.chat.thread!==m.thread)return;
  const c=p.chat;
  const req={pane:p.id,thread:m.thread,operation:op};
  const row=op==="save"?m.edit.row:(m.start?m.page:c.queue_rows).find(r=>r.key===id);
  if(op==="list")req.index=Number(id);
  else if(op==="resume")req.key=id;
  else if(!row)throw Error("Queue changed. Check the current messages.");
  else Object.assign(req,{key:row.key,index:row.index});
  if(op==="steer")req.turn=c.steer_turn;
  const valid=()=>modal===m&&connected&&state&&byId(m.pane)?.chat?.thread===m.thread;
  m.busy=true;m.error="";render();
  try{
    if(op==="save"){
      const {text,added,keep}=m.edit;
      if(!text.trim()&&!added.length&&!keep.length)throw Error("Enter a message or attach a file.");
      if(new Blob([text]).size>49152)throw Error("Message exceeds 48 KB.");
      const files=await uploadFiles(p.id,added,valid,n=>{if(valid()&&$("progress"))$("progress").textContent=n+"%";});
      if(!valid())return;
      Object.assign(req,{text,files,keep});
    }
    if(new Blob([JSON.stringify(req)]).size>64512)throw Error("Message too long. Shorten it before saving.");
    const result=await post("/api/chat/queue",req);
    if(!valid())return;
    if(op==="list"){
      if(result.total!==byId(p.id).chat.queued||queueSignature(byId(p.id).chat)!==queueSignature(c))throw Error("Queue changed. Try again.");
      Object.assign(m,{start:req.index,page:result.rows,signature:queueSignature(c)});
    }else if(op==="read"&&typeof result.text==="string"){
      m.edit={row,text:result.text,keep:row.files.map((_,i)=>i),added:[]};
    }else if(result.ok)modal=null;
    else throw Error("Queue change unconfirmed. Check the desktop.");
  }catch(error){
    m.error=error.message;
    if(m.start&&!m.edit){m.start=0;m.page=null;}
  }finally{m.busy=false;render();}
}
