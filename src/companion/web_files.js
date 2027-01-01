// Only references supplied by this conversation are sent to the file endpoint.
// Neither the browser nor the query string gets a desktop filesystem path.
const extensions="png jpg jpeg gif webp pdf csv tsv txt md json zip doc docx xlsx xls pptx mp3 mp4 wav mov html svg ipynb rtf odt ods odp ppt xml webm ogg flac tar gz".split(" ");
const fileLimit=12*1024*1024;
const extension=name=>name.split(".").pop().toLowerCase();
const imageName=name=>/\.(png|jpe?g|webp|gif)$/i.test(name);
const mediaTypes={png:"image/png",jpg:"image/jpeg",jpeg:"image/jpeg",webp:"image/webp",gif:"image/gif",
  pdf:"application/pdf",mp3:"audio/mpeg",mp4:"video/mp4",wav:"audio/wav",mov:"video/quicktime",webm:"video/webm",flac:"audio/flac",ogg:"audio/ogg"};
const sizeText=n=>n<1024?n+" B":n<1048576?Math.ceil(n/1024)+" KB":(n/1048576).toFixed(1)+" MB";
const localURLs=new Map();
function localURL(file){
  if(!localURLs.has(file))localURLs.set(file,URL.createObjectURL(file));
  return localURLs.get(file);
}
function releaseFiles(){
  const keep=new Set([...filesFor.values()].flat());
  for(const file of (modal?.edit||modal?.back?.edit)?.added||[])keep.add(file);
  for(const [file,url] of localURLs)if(!keep.has(file)){
    URL.revokeObjectURL(url);
    localURLs.delete(file);
  }
}
function localFiles(list,queue=false){
  return list.map((file,j)=>row(B(queue?"queue-local":"local-preview",
    (imageName(file.name)?'<img class="mini" alt="" src="'+localURL(file)+'">':i("FILE"))+clip(file.name),
    "g",j,"Preview "+file.name)+icon(queue?"remove-added":"remove-file","X","Remove "+file.name,"",j),"local-file")).join("");
}
function fileCard(name,ref,image){
  const id=JSON.stringify(ref);
  const label=i(image?"IMAGE":extension(name)==="pdf"?"FILE_PDF":"FILE")+clip(name);
  if(!ref)return row(label,"unshared");
  const thumb=image?B("preview",'<img alt="'+esc(name)+'" decoding="async">'+i("IMAGE"),"photo",id,"View "+name):"";
  return '<div class="asset">'+thumb+row(B("preview",label,"g",id,"Preview "+name)+
    icon("download","DOWNLOAD_SIMPLE","Download "+name,"",id),image?"caption":"file")+'</div>';
}
function messageFiles(m){
  const output=m.role==="assistant";
  const files=output?m.outputs:m.files;
  if(!files?.length)return "";
  return '<div class="'+(output?"outputs":"sent-files")+'">'+files.map((f,index)=>{
    const id=m.images?.[index]||m.uploads?.[index], name=output?f.name:f;
    return fileCard(name,output||id?{message:m.id,index,id}:null,output?imageName(name):!!m.images?.[index]);
  }).join("")+'</div>';
}

const thumbs=new Map(), observers=new Map();
function clearImages(){
  for(const observer of observers.values())observer.disconnect();
  observers.clear();
  for(const entry of thumbs.values()){
    entry.abort.abort();
    if(entry.url)URL.revokeObjectURL(entry.url);
  }
  thumbs.clear();
}
function observeImages(container,p){
  observers.get(container.id)?.disconnect();
  observers.delete(container.id);
  if(!p?.chat||!container.querySelector(".photo"))return;
  const observer=new IntersectionObserver(entries=>{
    for(const {isIntersecting,target} of entries){
      if(!isIntersecting||!target.isConnected||target.classList.contains("loaded"))continue;
      observer.unobserve(target);
      const key=JSON.stringify([p.id,p.chat.thread,target.dataset.id]);
      let entry=thumbs.get(key);
      if(!entry){
        entry={abort:new AbortController()};
        entry.ready=fetchFile(p,JSON.parse(target.dataset.id),true,entry.abort.signal).then(({blob})=>{
          if(!entry.abort.signal.aborted)entry.url=URL.createObjectURL(blob);
        }).catch(()=>{if(thumbs.get(key)===entry)thumbs.delete(key);});
      }
      thumbs.delete(key);
      thumbs.set(key,entry);
      while(thumbs.size>32){
        const oldest=thumbs.keys().next().value, old=thumbs.get(oldest);
        old.abort.abort();
        if(old.url)URL.revokeObjectURL(old.url);
        thumbs.delete(oldest);
      }
      entry.ready.then(()=>{
        if(!target.isConnected||entry.abort.signal.aborted)return;
        const img=target.querySelector("img");
        if(!entry.url){target.classList.add("missing");return;}
        img.onerror=()=>target.classList.add("missing");
        img.onload=()=>target.classList.add("loaded");
        img.src=entry.url;
      });
    }
  },{root:container,rootMargin:"180px"});
  observers.set(container.id,observer);
  container.querySelectorAll(".photo").forEach(el=>observer.observe(el));
}
function saveBlob(blob,name){
  const a=document.createElement("a");
  a.href=URL.createObjectURL(blob);
  a.download=name.replace(/[\\/\x00-\x1f]/g,"_");
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(()=>URL.revokeObjectURL(a.href),60000);
}
async function fetchFile(p,ref,thumbnail=false,signal,progress){
  const chunks=[];
  let offset=0,total,name,checksums;
  do{
    const checksum=offset?checksums?.[chunks.length-1]:undefined;
    if(offset&&!checksum)throw Error("Incomplete file. Try again.");
    const body=JSON.stringify({...ref,pane:p.id,thread:p.chat.thread,offset,thumbnail,checksum});
    const data=await api("/api/download",{method:"POST",body,signal},true);
    if(!Number.isSafeInteger(data.size)||data.size<0||data.size>fileLimit||!data.name||
       (total!=null&&(total!==data.size||name!==data.name)))throw Error("File changed. Try again.");
    if(!offset)checksums=data.checksums;
    total=data.size;name=data.name;
    const bytes=Uint8Array.from(atob(data.data),x=>x.charCodeAt(0));
    if(offset+bytes.length>total||(!bytes.length&&offset<total))throw Error("Incomplete file");
    chunks.push(bytes);offset+=bytes.length;
    progress?.(offset,total);
  }while(offset<total);
  return {blob:new Blob(chunks,{type:mediaTypes[extension(name)]||"application/octet-stream"}),name};
}

async function previewFile(p,id,direct=false,local=null){
  const view={type:"preview",pane:p.id,thread:p.chat.thread,back:modal,controller:new AbortController()};
  modal=view;render();
  try{
    const {blob,name}=local?{blob:local,name:local.name}:
      await fetchFile(p,JSON.parse(id),false,view.controller.signal,(n,size)=>{
        if(modal===view&&$("progress"))$("progress").textContent=sizeText(n)+" / "+sizeText(size);
      });
    if(modal!==view)return;
    const ext=extension(name);
    if(direct){
      saveBlob(blob,name);
      modal=view.back;render();
      return;
    }
    // Never load HTML, SVG or unrecognised file types as active web content.
    const text=/^(csv|txt|tsv|md|json|html|svg|xml|ipynb)$/.test(ext)?await blob.slice(0,65536).text():null;
    if(modal!==view)return;
    const type=mediaTypes[ext];
    const url=type?URL.createObjectURL(blob.slice(0,blob.size,type)):"";
    Object.assign(view,{blob,name,url,mime:type,text});
    if(navigator.share&&navigator.canShare){
      try{
        const file=new File([blob],name,{type:type||(text!=null?"text/plain":blob.type)});
        if(navigator.canShare({files:[file]}))view.share=file;
      }catch{} // Download is always available, including over HTTP on a LAN.
    }
  }catch(e){
    if(modal===view)view.error=e.message||"File unavailable";
  }finally{
    if(modal===view)render();
  }
}
function previewBody(m){
  if(m.error)return '<p role="alert">'+esc(m.error)+'</p>';
  if(!m.blob)return '<p id="progress" role="status">Loading file…</p>';
  let content="";
  if(imageName(m.name))content=B("zoom",'<img class="report" src="'+m.url+'" alt="'+esc(m.name)+'">',"zoom","","Zoom image");
  else if(m.mime==="application/pdf")content='<iframe class="report" src="'+m.url+'" title="PDF"></iframe>';
  else if(m.mime?.startsWith("video/"))content='<video class="report" controls playsinline src="'+m.url+'"></video>';
  else if(m.mime?.startsWith("audio/"))content='<audio class="report" controls src="'+m.url+'"></audio>';
  else if(m.text!=null)content=(m.blob.size>65536?sub("Previewing the first 64 KB"):"")+'<pre dir="auto">'+esc(m.text)+'</pre>';
  else content=sub("Download to open this file.");
  return row(g(sub(extension(m.name).toUpperCase()+" · "+sizeText(m.blob.size)))+
    (m.share?B("share-file","Share","chip blue"):"")+B("save",i("DOWNLOAD_SIMPLE")+"Download","chip blue"))+content;
}
function addFiles(p,files,edit){
  if(!state||byId(p.id)?.chat?.thread!==p.chat.thread||drafts.get(p.id)?.submitting||
      (edit&&(modal?.edit!==edit||modal.busy)))return;
  const list=[...(edit?edit.added:filesFor.get(p.id)||[]),...files];
  if(list.some(f=>!extensions.includes(extension(f.name))||!f.name.includes(".")||f.name.startsWith(".")||
    new Blob([f.name]).size>180||/[\\/:\x00-\x1f]/.test(f.name)))return showToast("Unsupported file type or name.");
  if(list.length+(edit?.keep.length||0)>8||list.some(f=>!f.size)||list.reduce((a,f)=>a+f.size,0)>fileLimit)
    return showToast("Choose up to 8 non-empty files, 12 MB total.");
  if(edit)edit.added=list;
  else filesFor.set(p.id,list);
  render();
}
function pickFiles(p,edit){
  const picker=document.createElement("input");
  picker.type="file";picker.multiple=true;
  picker.accept=extensions.map(ext=>"."+ext).join(",");
  picker.onchange=()=>addFiles(p,picker.files,edit);
  picker.click();
}
async function uploadFiles(pane,files,valid,progress){
  const ids=[],total=files.reduce((n,f)=>n+f.size,0);
  let sent=0;
  for(const f of files){
    let id="";
    for(let offset=0;offset<f.size;offset+=40960){
      const bytes=new Uint8Array(await f.slice(offset,offset+40960).arrayBuffer());
      if(!valid())throw Error("Upload cancelled. Check the session.");
      const reply=await post("/api/upload",{id,pane,name:f.name,offset,text:btoa(String.fromCharCode(...bytes))});
      if(!reply.id||(id&&reply.id!==id))throw Error("Incomplete upload");
      id=reply.id;
      sent+=bytes.length;
      progress?.(Math.round(sent*100/total));
    }
    ids.push(id);
  }
  return ids;
}
