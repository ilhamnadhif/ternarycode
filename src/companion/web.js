// Paired Companion UI. Embedded by src/companion.rs.
const icons={"ARROWS_CLOCKWISE": "\ue094", "ARROWS_LEFT_RIGHT": "\ue0a0", "ARROW_BEND_UP_RIGHT": "\ue026", "ARROW_CLOCKWISE": "\ue036", "ARROW_COUNTER_CLOCKWISE": "\ue038", "ARROW_RIGHT": "\ue06c", "ARROW_UP": "\ue08e", "ARROW_UP_RIGHT": "\ue092", "AT": "\ue0ac", "CARET_DOWN": "\ue136", "CARET_LEFT": "\ue138", "CARET_RIGHT": "\ue13a", "CARET_UP": "\ue13c", "CHAT_CIRCLE": "\ue168", "CHAT_CIRCLE_DOTS": "\ue16c", "CHECK": "\ue182", "CHECKS": "\ue53a", "CHECK_CIRCLE": "\ue184", "CIRCLE": "\ue18a", "CLOCK": "\ue19a", "CLOCK_COUNTER_CLOCKWISE": "\ue1a0", "COMMAND": "\ue1c4", "COPY": "\ue1ca", "CORNERS_IN": "\ue1ce", "CORNERS_OUT": "\ue1d0", "DESKTOP": "\ue560", "DOTS_THREE": "\ue1fe", "DOWNLOAD_SIMPLE": "\ue20c", "EYE": "\ue220", "FILE": "\ue230", "FILE_ARROW_DOWN": "\ue232", "FILE_PDF": "\ue702", "FOLDER": "\ue24a", "FOLDERS": "\ue260", "GIT_BRANCH": "\ue278", "GIT_DIFF": "\ue27c", "GIT_FORK": "\ue27e", "HASH": "\ue2a2", "IMAGE": "\ue2ca", "LIGHTNING": "\ue2de", "LINK": "\ue2e2", "LIST_CHECKS": "\ueadc", "LOCK_SIMPLE": "\ue308", "MAGNIFYING_GLASS": "\ue30c", "MAP_TRIFOLD": "\ue31a", "MINUS": "\ue32a", "MOON": "\ue330", "NOTE_PENCIL": "\ue34c", "PAPERCLIP": "\ue39a", "PAUSE": "\ue39e", "PENCIL_SIMPLE": "\ue3b4", "PLUG": "\ue946", "PLUS": "\ue3d4", "QUEUE": "\ue6ac", "SHIELD_CHECK": "\ue40c", "SHIELD_WARNING": "\ue412", "STOP": "\ue46c", "TABLE": "\ue476", "TERMINAL_WINDOW": "\ueae8", "TEXT_ALIGN_LEFT": "\ue484", "TRAY": "\ue4aa", "TREE_STRUCTURE": "\ue67c", "USER_CIRCLE": "\ue4c4", "WARNING": "\ue4e0", "WARNING_CIRCLE": "\ue4e2", "WIFI_SLASH": "\ue4f2", "X": "\ue4f6", "X_CIRCLE": "\ue4f8"};
const providers = {codex:"Codex", claude:"Claude Code", antigravity:"Antigravity", shell:"Shell"};
const keys = {"Esc":"\x1b","Ctrl C":"\x03","Tab":"\t","↑":"\x1b[A","↓":"\x1b[B","←":"\x1b[D","→":"\x1b[C","Enter":"\r"};
const drafts = new Map();
let modal=null, full=false, provider="codex", opening=null, previous="projects";
const $ = id => document.getElementById(id);
const on = v => v ? " on" : "";
const disabled = v => v ? " disabled" : "";
const byId = id => state.panes.find(p => p.id === Number(id));
const profile = id => state.profiles.find(a => a.id === id);
const paneName = p => p.task || p.label || "Untitled";
const agentName = p => providers[paneAgentKey(p)] || p.provider || "Agent";
const accountName = p => profile(p.profile)?.name || p.profile || agentName(p);
const attn = p => p.attention ?? (isUrgentPane(p) || p.status === "done");
const busy = p => p.activity?.working || p.status === "running";
const canSwitch = p => p.chat && p.supports_profiles && !p.read_only && !busy(p) && !p.prompt;
const empty = (svg,title,desc="") => `<div class="empty">${ic(svg)}<h2>${esc(title)}</h2>${esc(desc)}</div>`;
const post = (path,payload={}) => api(path,{method:"POST",body:JSON.stringify(payload)});
const input = (pane,action,text="",enter=false) => post(`/api/pane/${pane}/input`,{action,text,enter});
const projectList = () => state.projects.flatMap(p=>[p,...(p.worktrees||[]).map(w=>({...w,name:p.name+" / "+w.name,root:p.id}))]);
function resetWorkspace(){
  modal=opening=selectedPaneId=null;
  for(const d of drafts.values())clearTimeout(d.timer);
  drafts.clear();pendingConfig.clear();filesFor.clear();folded.clear();
  full=false;tab="projects";provider="codex";
}
function selectOpenedPane(){
  if(!opening)return;
  const p=state.panes.find(p=>!opening.before.has(p.id)&&p.project_id===opening.project&&paneAgentKey(p)===opening.agent);
  if(p){selectedPaneId=p.id;opening=null;tab="live";}
  else if(Date.now()>opening.until)opening=null;
}

// Draw the landscape locally, including on a phone with no internet connection.
function landscape(){
  const wave=(x,i)=>Math.sin(x/119+i*.54)*39+Math.sin(x/67+i*.38)*20+Math.cos(x/237+i*.25)*68;
  const ridges=Array.from({length:6},(_,i)=>{
    const paths=Array.from({length:26},(_,j)=>{
      const y=x=>(474+i*74+j*4+wave(x,i+j*.016)).toFixed(2);
      let d=`M-10 ${y(-10)}`;
      for(let x=0;x<=820;x+=10)d+=`L${x} ${y(x)}`;
      return j===0?`<path d="${d}V1150H-10Z" fill="${["#294fb1","#163eae","#103189","#092265","#071a46","#08142d"][i]}"/>`:
        `<path d="${d}" fill="none" stroke="#9dcaff" stroke-opacity="${(.47-j*.015).toFixed(3)}" stroke-width="1"/>`;
    });
    return paths.join("");
  }).join("");
  const stars=Array.from({length:120},(_,i)=>`<circle cx="${(i*139.81)%800}" cy="${(i*i*1.25)%510}" r="${i%4*.42+.45}" fill="white" opacity="${.18+i%5*.1}"/>`).join("");
  return `<svg class="scene" viewBox="0 0 800 1000" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
  <defs><linearGradient id="sky" x2="0%" y2="65%"><stop stop-color="#09142f"/><stop offset=".43" stop-color="#123582"/><stop offset=".84" stop-color="#487fec"/><stop offset="1" stop-color="#96c2ff"/></linearGradient></defs>
  <rect width="800" height="1000" fill="url(#sky)"/>${stars}
  <g transform="translate(545 398)" fill="none" stroke="#e6f2ff"><circle r="65" fill="#e7f3ff"/><circle r="107" opacity=".42"/><circle r="145" opacity=".22"/><circle r="201" opacity=".16"/></g>
  ${ridges}</svg>`;
}
let art;
function pairingScreen(){
  return `<div class="pair">
    <div class="landscape">${art??=landscape()}<div class="brand">${APP_LOGO} TernaryCode <span>Companion</span></div>
      <div class="caption mono">${ic("monitor")} Remote access</div></div>
    <form class="signin" id="pair-form">
      <h1>Connect to desktop</h1>
      <p>Open <b>Settings → Phone</b> in TernaryCode on your computer to get a pairing code.</p>
      <label>Pairing code<input id="p-code" required maxlength="20" autocomplete="one-time-code" autocapitalize="characters" spellcheck="false" placeholder="XXXX-XXXX-XXXX" value="${esc(draftCode)}"></label>
      <label>Device name<input id="p-name" maxlength="48" autocomplete="off" placeholder="My phone" value="${esc(draftName)}"></label>
      <div role="alert" class="error">${esc(pairError || (revoked?"Device access expired. Pair again to reconnect.":""))}</div>
      <button class="primary" ${disabled(pairing)}>${pairing?"Connecting…":"Connect"} ${ic("go")}</button>
      <footer class="row">${ic("lock")} ${IS_RELAY?"Cloudflare Relay":"Local network"} · Only pair a device you trust.</footer>
    </form></div>`;
}
function webLink(label,url){
  return `<button type="button" class="web-link" data-act="open-link" data-url="${esc(url)}" title="Open in TernaryCode · ${esc(url)}">${esc(label)}</button>`;
}
function inline(s,links=true){
  return s.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*|~~[^~\n]+~~|\*[^*\n]+\*|\[[^\]\n]+\]\(https?:\/\/(?:[^()\s]|\([^()\s]*\))+\)|\bhttps?:\/\/[^\s<>"`]+)/gi).map((t,i)=>{
    if(i%2===0)return esc(t);
    if(t[0]==="`")return "<code>"+esc(t.slice(1,-1))+"</code>";
    if(t.startsWith("**"))return "<strong>"+inline(t.slice(2,-2),links)+"</strong>";
    if(t[0]==="*")return "<em>"+inline(t.slice(1,-1),links)+"</em>";
    if(t[0]==="~")return "<del>"+inline(t.slice(2,-2),links)+"</del>";
    if(t[0]==="["){
      const end=t.indexOf("]("),label=t.slice(1,end);
      return links?webLink(label,t.slice(end+2,-1)):esc(label);
    }
    if(!links)return esc(t);
    let url=t.replace(/[.,;:!?\]}]+$/,"");
    if(url.endsWith(")")&&url.split(")").length>url.split("(").length)url=url.slice(0,-1);
    return webLink(url,url)+esc(t.slice(url.length));
  }).join("");
}
function richBlock(title,body){
  return '<div class="rich-block"><div class="row"><span class="clip">'+esc(title)+'</span>'+
    icon("copy-block","COPY","Copy "+title,"copy")+'</div>'+body+'</div>';
}
function codeText(text,lang){
  if(/^(diff|patch)$/i.test(lang))return text.split("\n").map(line=>{
    const tone=line.startsWith("+")?"green":line.startsWith("-")?"red":"";
    return '<span class="'+tone+'">'+esc(line)+'</span>';
  }).join("\n");
  if(!/^(js|jsx|ts|tsx|javascript|typescript|py|python|go|rust|rs|json|java|c|cpp|css|sql|bash|sh)$/i.test(lang))return esc(text);
  return text.split(/(\/\/[^\n]*|#[^\n]*|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|\b(?:const|let|var|func|function|return|def|class|import|from|async|await|if|else|for|while|match|fn|pub|use|type|interface|export|true|false|null|select|where|join|\d+)\b)/gi)
    .map((t,j)=>j%2?'<span class="'+(/^(\/\/|#)/.test(t)?"soft":/^['"]/.test(t)?"green":"blue")+'">'+esc(t)+'</span>':esc(t)).join("");
}
const taskMark=done=>'<span class="'+(done?"green":"muted")+'">'+i(done?"CHECK_CIRCLE":"CIRCLE")+'</span>';
function markdown(s,files=[]){
  // File cards below the answer already open these published local targets.
  if(files.length)s=s.replace(/(```[\s\S]*?```|`[^`\n]*`)|(!?)\[([^\]\n]*)\]\(([^)\n]+)\)/g,
    (all,code,image,label,url)=>code||!files.some(f=>f.url===url)?all:image?"":label);
  const lines=String(s||"").replace(/\r\n/g,"\n").split("\n"), out=[];
  const cells=l=>l.trim().replace(/^\||\|$/g,"").split(/(?<!\\)\|/).map(v=>inline(v.trim().replace(/\\\|/g,"|")));
  const bullet=/^\s*([-*+]|\d+[.)])\s+(.+)$/;
  for(let i=0;i<lines.length;i++){
    const line=lines[i], fence=line.match(/^\s*(```|~~~)\s*(\S*)/), list=line.match(bullet);
    if(fence){
      const code=[];
      while(++i<lines.length&&!lines[i].trimStart().startsWith(fence[1]))code.push(lines[i]);
      out.push(richBlock(fence[2]||"Code","<pre>"+codeText(code.join("\n"),fence[2])+"</pre>"));
    }else if(line.includes("|")&&/^\s*\|?\s*:?-{3,}:?\s*\|/.test(lines[i+1]||"")){
      const align=cells(lines[++i]).map(c=>c.endsWith(":")?c.startsWith(":")?"center":"right":"left");
      const tr=(l,tag)=>"<tr>"+cells(l).map((v,j)=>"<"+tag+' style="text-align:'+(align[j]||"left")+'">'+v+"</"+tag+">").join("")+"</tr>";
      let html='<div class="table-scroll"><table><thead>'+tr(line,"th")+"</thead><tbody>";
      while(lines[i+1]?.includes("|"))html+=tr(lines[++i],"td");
      out.push(richBlock("Table",html+"</tbody></table></div>"));
    }else if(/^#{1,6} /.test(line)){
      const h=Math.min(4,line.indexOf(" ")+1);
      out.push("<h"+h+">"+inline(line.replace(/^#+ /,""))+"</h"+h+">");
    }else if(/^\s*>/.test(line)){
      const quote=[];
      do{quote.push(inline(lines[i++].replace(/^\s*> ?/,"")));}while(/^\s*>/.test(lines[i]||""));
      i--;out.push("<blockquote>"+quote.join("<br>")+"</blockquote>");
    }else if(/^\s*(?:-{3,}|\*{3,}|_{3,})\s*$/.test(line)){
      out.push("<hr>");
    }else if(list){
      const ordered=/^\d/.test(list[1]), items=[];
      let match=list;
      do{
        const task=match[2].match(/^\[([xX ])\]\s+(.+)$/);
        items.push(task?'<li class="task">'+taskMark(task[1]!==" ")+'<span>'+inline(task[2])+'</span></li>':
          "<li>"+inline(match[2])+"</li>");
        match=lines[i+1]?.match(bullet);
        if(!match||/^\d/.test(match[1])!==ordered)break;
        i++;
      }while(true);
      out.push((ordered?'<ol start="'+parseInt(list[1],10)+'">':"<ul>")+items.join("")+(ordered?"</ol>":"</ul>"));
    }else if(line.trim())out.push("<p>"+inline(line)+"</p>");
  }
  return '<div class="message">'+out.join("")+'</div>';
}
function diffView(text){
  return '<details><summary>Changes</summary><pre>'+text.split("\n").map(l=>
    '<span class="'+(l.startsWith("+")?"green":l.startsWith("-")?"red":"")+'">'+esc(l)+'</span>').join("\n")+'</pre></details>';
}
// Keep the live tail small. Only retain scrollback for the conversation being read.
let reading;
function mergeTail(p){
  const c=p.chat;
  if(!c){reading=null;return;}
  if(reading?.pane===p.id&&reading.thread===c.thread&&c.older){
    const start=reading.items.findIndex(m=>m.id===c.items[0]?.id);
    if(start>=0){
      reading.items=reading.items.slice(0,start).concat(c.items);
      return;
    }
  }
  reading={pane:p.id,thread:c.thread,items:c.items,older:c.older};
}
async function earlier(){
  const r=reading;
  if(!r?.older||r.loading||!r.items.length)return;
  r.loading=true;
  r.failed=false;
  const message=r.items[0].id;
  const button=$("earlier");
  if(button)button.textContent="Loading…";
  try{
    const data=await post("/api/chat/history",{pane:r.pane,thread:r.thread,message});
    if(reading!==r||r.items[0]?.id!==message)return;
    const feed=$("term-body"), bottom=feed.scrollHeight-feed.scrollTop;
    r.items=data.items.concat(r.items);
    r.older=data.older;
    r.loading=false;
    render();
    feed.scrollTop=feed.scrollHeight-bottom;
    scrollState();
  }catch{
    r.failed=true;
    if(reading===r&&$("earlier"))$("earlier").textContent="Retry loading earlier messages";
  }finally{r.loading=false;}
}
// Already paged-in objects are immutable. Don't parse the whole history again
// for each live token, quota update or draft keystroke.
const renderedMessages=new WeakMap();
function messageBody(m){
  if(!renderedMessages.has(m))renderedMessages.set(m,markdown(m.text,m.outputs));
  return renderedMessages.get(m);
}
function agentState(task){
  const tone=["live","error","done","waiting"].includes(task.tone)?task.tone:"quiet";
  return '<span class="task-state '+tone+'">'+esc(task.label)+'</span>';
}
function taskRows(tasks){
  const done=tasks.filter(a=>a.tone==="done").length;
  const rows=tasks.map(a=>B("agent-detail",agentTile(a.provider,19)+
    g(clip(a.title)+'<small>'+(a.native?"Subagent":"Delegated agent")+
    ' · '+agentState(a)+'</small>')+i("CARET_RIGHT"),"task-row",a.key)).join("");
  if(tasks.length===1)return rows;
  return '<details class="team" data-keep="agents-'+esc(tasks[0].key)+'"'+(done===tasks.length?"":" open")+'><summary>'+
    ic("right","s14 arrow")+'Delegated tasks · '+done+' of '+tasks.length+' completed</summary>'+rows+'</details>';
}
function taskDetail(p,m){
  const tasks=p.chat?.thread===m.thread?p.chat.agents||[]:[];
  const index=tasks.findIndex(a=>a.key===m.key), task=tasks[index], n=tasks.length;
  const nav=task&&n>1?'<small class="mono">'+(index+1)+' / '+n+'</small>'+
    icon("agent-detail","CARET_LEFT","Previous task","",tasks[(index+n-1)%n].key)+
    icon("agent-detail","CARET_RIGHT","Next task","",tasks[(index+1)%n].key):"";
  const bar=icon("close-settings","CARET_LEFT","Back to chat")+i("LOCK_SIMPLE")+g("Read only")+nav;
  let body="";
  if(task){
    const provider=providers[task.provider]||task.provider;
    const time=task.seconds==null?"":Math.floor(task.seconds/60)+":"+String(task.seconds%60).padStart(2,"0");
    const meta=[task.model,time].filter(Boolean).join(" · ");
    const turn=(fromParent,text)=>!text?"":fromParent?
      '<div class="row by parent"><span class="small">Main session</span>'+esc(agentName(p))+agentTile(paneAgentKey(p),17)+'</div><div class="bubble user">'+markdown(text)+'</div>':
      '<article class="answer"><div class="row by">'+agentTile(task.provider,17)+esc(provider)+'</div>'+markdown(text)+'</article>';
    body='<small>'+(task.native?"Subagent":"Delegated agent")+'</small><h2>'+esc(task.title)+'</h2>'+
      row(agentState(task)+(meta?'<small class="clip">'+esc(meta)+'</small>':""))+
      (task.history||[]).map(([parent,text])=>turn(parent,text)).join("")+turn(true,task.brief);
    if(task.activity.length)body+='<details class="steps" data-keep="activity-'+esc(task.key)+'"'+(task.tone==="live"?" open":"")+'><summary>'+
      ic("right","s14 arrow")+task.activity.length+(task.activity.length===1?" step":" steps")+'</summary><ol class="task-steps">'+task.activity.map(step=>
      '<li class="'+(step.failed?"issue":step.running?"working":"")+'">'+
      i(step.failed?"WARNING":step.running?"CLOCK":"CHECK")+'<span>'+esc(step.label)+'</span></li>').join("")+'</ol></details>';
    body+=turn(false,task.question)+turn(true,task.answer)+turn(false,task.response);
    if(task.report && task.report!==task.question)body+=task.response?
      '<article class="answer"><small>Report</small>'+markdown(task.report)+'</article>':turn(false,task.report);
    if(task.partial)body+='<small>More detail on desktop</small>';
  }else body=sub("This task is no longer available.");
  return '<section role="dialog" aria-modal="true" aria-label="Agent activity" class="sheet task-detail">'+
    row(bar,"task-bar")+'<div class="scroll">'+body+'</div></section>';
}
function chatBody(p){
  const c=p.chat, items=reading.items, parts=[];
  const groups=new Map();
  for(const task of c.agents||[]){
    if(!groups.has(task.anchor))groups.set(task.anchor,[]);
    groups.get(task.anchor).push(task);
  }
  if(reading.older)parts.push(`<button id="earlier" data-act="earlier">${reading.loading?"Loading…":reading.failed?"Retry loading earlier messages":"Load earlier messages"}</button>`);
  // A known anchor may still be on an older page. Render it only with its message.
  const earlier=[...groups].filter(([anchor])=>anchor==null||(!reading.older&&!items.some(m=>m.id===anchor))).flatMap(([,tasks])=>tasks);
  if(earlier.length)parts.push('<small>Earlier tasks</small>'+taskRows(earlier));
  for(let i=0;i<items.length;i++){
    const m=items[i];
    parts.push(`<span id="msg-${m.id}"></span>`);
    if(m.role==="user"){
      parts.push(`<div class="bubble user">${messageBody(m)}${m.files.map((f,j)=>m.images?.[j]?photo(m,j,f):`<div class="small">${esc(f)}</div>`).join("")}</div>`);
      if(groups.has(m.id)){parts.push(taskRows(groups.get(m.id)));groups.delete(m.id);}
    }else if(m.role==="assistant"){
      const stats=[m.model,m.ms?Math.round(m.ms/100)/10+"s":"",m.tokens?fmtTokens(m.tokens)+" tok":""].filter(Boolean).join(" · ");
      parts.push(`<article class="answer"><div class="byline row by">${agentTile(paneAgentKey(p))}${esc(agentName(p))}<span class="small clip">${esc(stats)}</span>
        <button class="ic copy" data-act="copy" data-id="${m.id}" aria-label="Copy response">${ic("copy")}</button></div>${messageBody(m)}${outputs(m)}</article>`);
    }else if(m.role==="tool"){
      const tools=[m];
      while(items[i+1]?.role==="tool")tools.push(items[++i]);
      const last=tools.at(-1), errors=tools.filter(x=>x.state==="failed").length;
      parts.push(`<details class="steps" data-keep="tools-${m.id}"><summary>${ic("right","s14 arrow")}${errors?`<span class="warn">${errors} failed · </span>`:""}${tools.length} step${tools.length===1?"":"s"} · <span class="clip">${esc(last.text)}</span></summary>
        ${tools.map(t=>`<div class="tool"><span class="${stInfo(t.state)[1]}">${esc(t.text)}</span> <span class="mono">${esc(t.target)}</span>${t.diff?diffView(t.diff):""}</div>`).join("")}</details>`);
    }else parts.push(`<div class="note ${m.role==="error"?"error":""}">${esc(m.text)}</div>`);
  }
  if(c.plan.length||c.proposal){
    parts.push(`<details class="box" data-keep="plan" open><summary>${ic("right","s14 arrow")}<b>Plan</b>${c.plan.length?`<span class="muted">${c.plan.filter(s=>s.status==="done").length} / ${c.plan.length}</span>`:""}</summary>
      ${markdown(c.proposal)}${c.plan.map(s=>`<div class="row">${ic(stInfo(s.status)[0],"s14 "+stInfo(s.status)[1])}${esc(s.label)}</div>`).join("")}
      ${c.can_implement&&!p.read_only?'<button class="btn" data-act="implement">Implement plan</button>':""}</details>`);
  }
  if(c.error&&items.at(-1)?.text!==c.error)parts.push(`<div class="note error">${esc(c.error)}</div>`);
  if(busy(p))parts.push(`<div class="row small">${ic("notch","s14 spin running")} Working…</div>`);
  if(!parts.length)parts.push(`<div class="empty">${agentTile(paneAgentKey(p))}<h2>${esc(agentName(p))}</h2>${esc(p.activity?.label||p.project_name)}</div>`);
  return parts.join("");
}

function questionCard(q,native){
  const choices=(q.options||[]).map(o=>{
    const text=`<span><strong>${esc(o.label)}</strong>${o.description?`<small>${esc(o.description)}</small>`:""}</span>`;
    return q.multi?`<label class="row"><input type="checkbox" value="${o.index}" ${o.checked?"checked":""}>${text}</label>`:
      `<button class="choice ${o.role==="deny"?"danger":""}" data-act="answer" data-id="${o.index}">${text}</button>`;
  }).join("");
  const free=native&&q.kind==="question";
  return `<section class="question" id="question" data-question="${esc(q.id)}">
    <div class="spread"><b>${esc(q.title)}${q.step?` · ${q.step.index+1}/${q.step.total}`:""}</b>${q.can_cancel?'<button class="link" data-act="cancel-answer">Cancel</button>':""}</div>
    ${q.question?`<div>${esc(q.question)}</div>`:""}${q.detail?`<pre>${esc(q.detail)}</pre>`:""}${choices}
    ${q.multi||free?`<div class="row">${free?'<input id="write-in" placeholder="Write an answer…" aria-label="Custom answer">':""}<button class="primary" data-act="submit-answer">Submit</button></div>`:""}
    </section>`;
}
function openSpawn(target){
  const all=projectList(), pr=all.find(t=>t.id===Number(target));
  if(!pr)return;
  const agent=paneAgentKey(currentPane()||{});
  modal={type:"spawn",target:pr.id,agent:providers[agent]&&agent!=="shell"?agent:"codex",account:""};
  refreshSessions(pr);
}
function refreshSessions(pr){
  post(`/api/project/${pr.root||pr.id}/sessions/refresh`).catch(()=>showToast("Couldn't refresh sessions"));
}
function settingsSheet(){
  const size=(key,title)=>`<div class="spread">${title}<div class="row"><button class="btn" data-act="smaller" data-id="${key}" aria-label="Decrease ${title}">−</button><span class="mono">${prefs[key]}px</span><button class="btn" data-act="larger" data-id="${key}" aria-label="Increase ${title}">+</button></div></div>`;
  return `<div class="stack"><div class="row small">${ic("monitor")}${esc(hostTitle())}<span class="grow"></span>${connected?"Connected":"Reconnecting…"}</div>
    <div class="spread">Appearance<button class="btn" data-act="toggle-theme">${ic("moon")} ${prefs.theme==="dark"?"Dark":"Light"}</button></div>
    ${size("chatSize","Chat text")}${size("fontSize","Terminal text")}
    <div class="spread">Wrap terminal lines<button class="btn" data-act="toggle-wrap">${prefs.wrap?"On":"Off"}</button></div>
    <button class="btn danger" data-act="disconnect">Disconnect device</button></div>`;
}
function patch(el,html,key=""){
  if(!el||el._html===html&&el._key===key)return false;
  const keep=el._key===key;
  const details=new Map();
  const offsets=new Map();
  if(keep&&el.id==="term-body")el.querySelectorAll(".message").forEach(msg=>{
    const id=msg.parentElement.previousElementSibling?.id;
    msg.querySelectorAll(".rich-block pre,.table-scroll").forEach((block,j)=>{
      if(block.scrollLeft)offsets.set(id+"-"+j,block.scrollLeft);
    });
  });
  if(keep)el.querySelectorAll("details[data-keep]").forEach(d=>details.set(d.dataset.keep,d.open));
  const y=keep?el.scrollTop:0, x=keep?el.scrollLeft:0;
  el.innerHTML=html;el._html=html;el._key=key;
  el.querySelectorAll("details[data-keep]").forEach(d=>{if(details.has(d.dataset.keep))d.open=details.get(d.dataset.keep);});
  if(offsets.size)el.querySelectorAll(".message").forEach(msg=>{
    const id=msg.parentElement.previousElementSibling?.id;
    msg.querySelectorAll(".rich-block pre,.table-scroll").forEach((block,j)=>{
      block.scrollLeft=offsets.get(id+"-"+j)||0;
    });
  });
  el.scrollTop=y;el.scrollLeft=x;
  return true;
}
function scrollState(){
  const feed=$("term-body");
  if(feed&&$("latest"))$("latest").style.display=feed.scrollHeight-feed.clientHeight-feed.scrollTop>65?"flex":"none";
}
function fitInput(){
  const inp=$("prompt-input");
  if(inp){inp.style.height="auto";inp.style.height=inp.scrollHeight+"px";}
}
const folder=()=>`<svg class="folder" viewBox="0 0 26 23" fill="none" aria-hidden="true"><path d="M1 5Q1 2 4 2H9L12 5H22Q25 5 25 8V17Q25 20 22 20H4Q1 20 1 17Z" fill="currentColor" opacity=".59"/><rect x="1" y="7" width="24" height="13.5" rx="2.7" fill="currentColor"/><path d="M2 8H24" stroke="#fff" opacity=".25"/></svg>`;
const tabs=['Projects','Inbox','Accounts'],navs=['FOLDERS','TRAY','USER_CIRCLE'];

const i=k=>`<i aria-hidden="true">${icons[k]||""}</i>`;
const B=(act,html,cls="",id="",label="",off=false)=>`<button type="button" class="${cls}" data-act="${act}" data-id="${esc(id)}"${label?' aria-label="'+esc(label)+'"':""}${disabled(off)}>${html}</button>`;
const icon=(act,k,label,cls="",id="")=>B(act,i(k),"ic "+cls,id,label);
const row=(html,cls="")=>`<div class="row ${cls}">${html}</div>`, g=t=>`<div class="g">${t}</div>`, gap=g("");
const clip=t=>`<span class="clip">${esc(t)}</span>`, sub=t=>`<small class="clip">${esc(t)}</small>`;
const lbl=t=>`<div class="label">${esc(t)}</div>`, box=t=>`<div class="box">${t}</div>`;
const btn=(a,t,c="",id="",off=false)=>B(a,t,"btn "+c,id,"",off);
const item=(a,k,t,id="",desc="",right=i("CARET_RIGHT"),off=false)=>B(a,(k?i(k):"")+g(esc(t)+(desc?sub(desc):""))+right,"item",id,"",off);
const seg=(act,opts,key)=>`<div class="seg">${opts.map(([id,t])=>B(act,t,on(id===key),id)).join("")}</div>`;
const folded=new Set(), pendingConfig=new Map(), filesFor=new Map();
const types=Object.keys(providers).slice(0,3);
const providerTabs=(act,selected,shell=false)=>seg(act,(shell?types.concat("shell"):types).map(k=>[k,agentTile(k,20)+(k==="antigravity"?"Agy":k==="claude"?"Claude":providers[k])]),selected);
function nav(){
  const n=state.panes.filter(attn).length;
  return tabs.map((t,j)=>`<button data-act="tab" data-tab="${t.toLowerCase()}" class="${on(t.toLowerCase()===tab)}"><span class="navicon">${i(navs[j])}${j===1&&n?`<span class="badge">${n>99?"99+":n}</span>`:""}</span>${t}</button>`).join("");
}
function topBar(){
  const action=tab==="accounts"?icon("events","CLOCK_COUNTER_CLOCKWISE","Recent activity"):tab==="inbox"?icon("seen-all","CHECKS","Mark all seen"):icon("search","MAGNIFYING_GLASS","Search");
  return '<header>'+row(APP_LOGO+' TernaryCode','brand')+gap+
    B("open-settings",`<span class="dot ${connected?'green':'amber'}"></span>`+clip(connected?state.host_os:"Reconnecting")+i("CARET_DOWN"),"host")+'</header>'+
    row(g("<h1>"+tabs.find(t=>t.toLowerCase()===tab)+"</h1>")+action,"title");
}
function hit(p){
  const a=effectivePaneStatus(p), running=busy(p)&&!p.rate_limit;
  const stat=`<span class="stat ${stInfo(a)[1]}">${running?'<span class="spin"></span>':i(p.read_only?"LOCK_SIMPLE":attn(p)?"WARNING_CIRCLE":"CHECK_CIRCLE")}${esc(effectivePaneLabel(p))}</span>`;
  const session=projectList().find(t=>t.id===p.project_id)?.sessions?.find(s=>s.live_pane===p.id);
  return B("focus",agentTile(paneAgentKey(p),20)+g('<span class="clip name">'+esc(paneName(p))+'</span><small>'+stat+'<span class="sep">·</span>'+clip(p.profile?accountName(p):agentName(p))+'</small>')+
    (p.id===selectedPaneId&&tab==="live"?i("CHECK"):`<time>${esc(session?.age==="live"?"":session?.age)}</time>`),"hit",p.id);
}
function tree(list){
  const seen=new Set();
  function walk(xs){
    let html="";
    for(const p of xs){
      if(seen.has(p.id))continue;
      seen.add(p.id);
      html+='<div class="node">'+hit(p)+walk(list.filter(x=>x.parent_pane===p.id))+'</div>';
    }
    return html?'<div class="tree">'+html+'</div>':"";
  }
  return walk(list.filter(p=>!list.some(x=>x.id===p.parent_pane)))+walk(list);
}
const git=name=>name?'<span class="row tiny git">'+i("GIT_BRANCH")+clip(name)+'</span>':"";
const pencil=p=>icon("open-spawn","NOTE_PENCIL","New or resume in "+p.name,"write",p.id);
function projects(){
  const panes=pr=>state.panes.filter(s=>s.project_id===pr.id);
  const groups={active:[],idle:[]};
  for(const p of state.projects){
    groups[p.active?"active":"idle"].push(p);
  }
  function repo(p){
    const list=panes(p), w=p.worktrees||[], has=list.length||w.length;
    const head=folder()+'<b class="clip">'+esc(p.name)+'</b>'+git(p.branch)+gap;
    return '<section class="repo">'+row((has?B("fold",head+i(folded.has(p.id)?"CARET_RIGHT":"CARET_DOWN"),"g",p.id):row(head,"g"))+pencil(p),"repohead")+
      (folded.has(p.id)?"":tree(list)+w.map(t=>row(git(t.branch||t.name)+sub("Worktree")+gap+pencil(t),"workhead")+tree(panes(t))).join(""))+'</section>';
  }
  function group(key,title){
    const entries=groups[key], closed=folded.has(key);
    if(!entries.length)return "";
    return `<section class="project-group" data-group="${key}">
      <button type="button" data-act="group" data-id="${key}" aria-expanded="${!closed}">
        ${i(closed?"CARET_RIGHT":"CARET_DOWN")}${title}<span>${entries.length}</span>
      </button>${closed?"":entries.map(repo).join("")}</section>`;
  }
  return group("active","Active")+group("idle","Idle")||empty("folder","No projects","Open a project on your desktop.");
}
function inbox(){
  return state.panes.filter(attn).map(p=>'<section class="notice">'+hit(p)+
    B("focus",esc(p.prompt?.question||p.prompt?.title||p.message||p.rate_limit?.reason||p.chat?.items.at(-1)?.text||"Open session"),"jump",p.id)+
    (p.prompt||p.read_only?"":B(p.rate_limit?"dismiss_limit":"seen",p.rate_limit?"Dismiss limit":"Mark seen","chip blue",p.id))+'</section>').join("")||
    empty("tray","You're all caught up","Questions, approvals and results will appear here.");
}
// Match the desktop's quota_percent. Only a fully spent window reads 100%.
const usedPercent=v=>v>=100?100:Math.min(99,Math.max(0,Math.round(v)));
function usageWindows(a){
  return [a?.window_5h,a?.window_weekly].filter(w=>Number.isFinite(w?.used_pct))
    .map(w=>({label:w.label==="Weekly"?"Wk":w.label,pct:usedPercent(w.used_pct)}));
}
const usageSummary=a=>usageWindows(a).map(w=>w.label+" "+w.pct+"%").join(" · ");
function accountPicker(p,m){
  const options=choices(p,m.agent).sort((a,b)=>Number(b.id===m.account)-Number(a.id===m.account));
  if(!options.length)return sub("No available accounts.");
  return row(g("Account")+clip("Quota used"),"usage-heading")+options.map(a=>{
    const selected=a.id===m.account, name=a.name||a.id;
    const hint=[a.account_hint,a.id].find(t=>t&&t!==name);
    const meters=usageWindows(a).map(({label,pct})=>
      `<span class="usage-window"><span>${esc(label)}</span><span aria-hidden="true" class="ring" style="--pct:${pct}%"></span><b class="${pct>=90?"amber":""}">${pct}%</b></span>`).join("");
    return B("account",g(row(clip(name)+tick(selected),"usage-name")+(hint?sub(hint):""))+
      '<span class="usage-windows">'+(meters||'<span aria-label="Usage unavailable">—</span>')+'</span>',
      "item usage-option"+on(selected),a.id,[name,hint,selected?"Selected":"",meters?usageSummary(a)+" used":"Usage unavailable"].filter(Boolean).join(", "));
  }).join("");
}
function meter(w){
  if(!w)return "";
  const pct=w.used_pct==null?null:usedPercent(w.used_pct);
  return '<div class="cap">'+row(sub(w.label)+gap+sub(fmtReset(w.resets_at_unix)||"")+clip(pct==null?fmtTokens(w.tokens)+" tok":pct+"%"))+
    (pct==null?"":`<div class="rail"><div class="${pct>=90?'amber':'blue'}" style="width:${Math.max(0,Math.min(100,pct))}%"></div></div>`)+'</div>';
}
function accounts(){
  return providerTabs("provider",provider)+sub("Auto-switch · "+state.failover_mode)+
    (state.profiles.filter(a=>normalizeAgent(a.provider)===provider).map(a=>{
      const [s,label]=ACCOUNT_MAP[a.state]||["idle",a.state];
      const panes=state.panes.filter(p=>p.profile===a.id);
      return '<section class="quota">'+row(agentTile(provider)+g('<b class="clip">'+esc(a.name)+'</b>')+sub(a.plan_type)+`<span class="stat ${stInfo(s)[1]}">${esc(label)}</span>`)+
        sub([a.account_hint,a.tokens_in+a.tokens_out?fmtTokens(a.tokens_in+a.tokens_out)+" tok":""].filter(Boolean).join(" · "))+
        (meter(a.window_5h)+meter(a.window_weekly)||sub(a.quota_pct!=null?usedPercent(100-a.quota_pct)+"% used":"Usage unavailable"))+
        panes.map(p=>B("focus",clip(p.project_name+" / "+paneName(p))+i("ARROW_UP_RIGHT"),"chip blue",p.id)).join("")+'</section>';
    }).join("")||empty("user","No connected accounts","Add accounts in desktop settings."));
}

// One write in flight per pane. Keep edits typed during a round trip and
// reconcile echoed snapshots only after the desktop replies with its revision.
function draftFor(id){
  if(!drafts.has(id))drafts.set(id,{version:0,text:"",base:"",dirty:false});
  return drafts.get(id);
}
function accept(d,remote,keep=false){
  d.version=remote.version;d.base=remote.text;
  if(!keep)d.text=remote.text;
  d.dirty=d.text!==d.base;d.conflict=null;d.retry=d.offline=false;
}
function merge(d,remote){
  if(!remote||remote.version<=d.version)return;
  if(d.flight||d.composing){if(!d.next||remote.version>d.next.version)d.next=remote;return;}
  if(d.dirty&&d.text!==remote.text){d.conflict=remote;return;}
  accept(d,remote);
}
function receiveDrafts(){
  for(const [id,d] of drafts){
    const pane=byId(id);
    if(!pane){clearTimeout(d.timer);drafts.delete(id);filesFor.delete(id);pendingConfig.delete(id);continue;}
    merge(d,pane.chat?.draft);
    if(d.offline&&d.dirty&&!d.conflict&&!d.flight)schedule(id,d);
  }
  for(const [id,config] of pendingConfig)applyConfig(id,config);
}
function schedule(id,d){
  clearTimeout(d.timer);
  d.timer=setTimeout(()=>writeDraft(id).catch(fail),100);
}
async function writeDraft(id,op="edit"){
  const d=draftFor(id);
  clearTimeout(d.timer);
  if(d.flight){
    if(op!=="edit"){
      const before=d.text;
      await d.flight;
      if(d.text===before&&drafts.get(id)===d)return writeDraft(id,op);
      showToast("Draft changed. Review before sending.");
    }
    return;
  }
  if(!state||!byId(id)?.chat?.draft||d.conflict||d.composing||!d.version)return;
  if(!connected){d.retry=d.offline=true;return;}
  const text=d.text, files=filesFor.get(id)||[];
  if(op==="edit"?!d.dirty:(!text.trim()&&!files.length))return;
  const version=d.version;
  d.offline=false;
  d.sending=op!=="edit";
  if(d.sending&&$("prompt-input")?.dataset.pane===String(id))$("prompt-input").readOnly=true;
  // Defer validation until flight is assigned, even when validation throws.
  d.flight=Promise.resolve().then(async()=>{
    try{
      const ids=d.sending?await uploadFiles(id,files):[];
      const body={pane:id,version,text,operation:op,files:ids};
      if(new Blob([JSON.stringify(body)]).size>64512)throw Error("Draft too large to sync. Shorten it before sending.");
      const data=await api("/api/draft",{method:"POST",body:JSON.stringify(body),keepalive:document.hidden});
      if(drafts.get(id)!==d)return;
      if(data.error)throw Error(data.error);
      if(data.conflict){
        if(!d.sending&&data.conflict.text===d.text)accept(d,data.conflict);
        else d.conflict=data.conflict;
      }else if(data.draft){
        accept(d,data.draft,d.text!==text);
        if(d.sending){
          filesFor.delete(id);
          if(currentPane()?.id===id&&$("term-body"))$("term-body").scrollTop=$("term-body").scrollHeight;
        }
      }else throw Error("No draft confirmation from desktop.");
    }catch(error){
      d.retry=true;
      d.offline=!connected||error instanceof TypeError;
      if(d.sending&&d.offline)throw Error("Send unconfirmed. Check the chat before retrying.");
      throw error;
    }finally{
      d.flight=null;d.sending=false;
      if(d.next){const next=d.next;d.next=null;merge(d,next);}
      if(drafts.get(id)===d){
        if(d.dirty&&!d.retry&&!d.conflict&&!d.composing)schedule(id,d);
        if(state&&tab==="live"&&currentPane()?.id===id)render();
      }
    }
  });
  return d.flight;
}
function edited(el){
  const id=Number(el.dataset.pane), d=draftFor(id);
  d.text=el.value;d.dirty=d.text!==d.base;
  if(byId(id)?.chat&&!d.composing){schedule(id,d);suggest(el);}
  fitInput();
}
async function send(op="send"){
  const el=$("prompt-input");
  if(!el)return;
  if(!connected){showToast("Waiting for desktop. Send when reconnected.");return;}
  const id=Number(el.dataset.pane), p=byId(id), d=draftFor(id);
  if(!p||p.read_only||d.composing||d.submitting)return;
  d.submitting=true;
  try{
    if(p.chat){await writeDraft(id,op);return;}
    const text=el.value;
    await input(id,"",text,true);
    if(el.value===text){d.text=el.value="";fitInput();}
  }finally{d.submitting=false;}
}

// Keep binary data out of state and load only images in or near the visible chat.
// Streaming replaces the message DOM, so retain requests across patches of this pane.
function photo(m,j,name){
  return B("preview",`<img alt="${esc(name)}" decoding="async"><span class="clip">${esc(name)}</span>`,
    "photo",m.id+"-"+j,"View "+name);
}
const thumbs=new Map();
let observing;
function observeImages(feed,p){
  observing?.disconnect();
  thumbs.forEach((entry,key)=>{
    if(!feed||entry.pane!==p.id||entry.thread!==p.chat?.thread||!feed.querySelector('.photo[data-id="'+key+'"]')){
      entry.abort.abort();
      if(entry.url)URL.revokeObjectURL(entry.url);
      thumbs.delete(key);
    }
  });
  if(!feed||!p.chat)return;
  observing=new IntersectionObserver(entries=>{
    for(const {isIntersecting,target} of entries){
      if(!target.isConnected||!isIntersecting)continue;
      observing.unobserve(target);
      const key=target.dataset.id;
      let entry=thumbs.get(key);
      if(!entry){
        entry={pane:p.id,thread:p.chat.thread,abort:new AbortController()};
        thumbs.set(key,entry);
        entry.ready=fetchFile(p,key,true,entry.abort.signal).then(({blob})=>{
          if(!entry.abort.signal.aborted)entry.url=URL.createObjectURL(blob);
        }).catch(()=>{ /* Missing or unsupported images retain a tappable filename. */ });
      }
      entry.ready.then(()=>{
        if(!target.isConnected)return;
        const img=target.querySelector("img");
        if(!entry.url){target.classList.add("missing");return;}
        img.onerror=()=>target.classList.add("missing");
        img.onload=()=>target.classList.add("loaded");
        img.src=entry.url;
      });
    }
  },{root:feed,rootMargin:"160px"});
  feed.querySelectorAll(".photo").forEach(el=>observing.observe(el));
}
function outputs(m){
  if(!m.outputs?.length)return "";
  return '<div class="outputs">'+m.outputs.map((file,j)=>{
    const id=m.id+"-"+j, kind=file.name.split(".").pop().toLowerCase();
    if(["png","jpg","jpeg","gif","webp"].includes(kind))return photo(m,j,file.name);
    return row(B("preview",'<span class="type">'+i(kind==="pdf"?"FILE_PDF":"FILE")+'</span>'+g(clip(file.name)+sub(kind.toUpperCase())),"g",id)+
      icon("download","DOWNLOAD_SIMPLE","Download "+file.name,"blue",id),"file");
  }).join("")+'</div>';
}
function saveBlob(blob,name){
  const a=document.createElement("a");
  a.href=URL.createObjectURL(blob);a.download=name;a.click();
  setTimeout(()=>URL.revokeObjectURL(a.href),60000);
}
async function fetchFile(p,id,thumbnail=false,signal){
  const [message,index]=id.split("-").map(Number), chunks=[];
  const handle=reading.items.find(m=>m.id===message)?.images?.[index];
  let offset=0,total,name;
  do{
    const body=JSON.stringify({pane:p.id,message,index,offset,id:handle,thread:p.chat.thread,thumbnail});
    const data=await api("/api/download",{method:"POST",body,signal},thumbnail);
    if(total!=null&&(total!==data.size||name!==data.name))throw Error("File changed. Try again.");
    total=data.size;name=data.name;
    const bytes=Uint8Array.from(atob(data.data),x=>x.charCodeAt(0));
    if(!bytes.length&&offset<total)throw Error("Incomplete file");
    chunks.push(bytes);offset+=bytes.length;
  }while(offset<total);
  const ext=name.split(".").pop().toLowerCase();
  const type=({png:"image/png",jpg:"image/jpeg",jpeg:"image/jpeg",gif:"image/gif",webp:"image/webp",pdf:"application/pdf"})[ext];
  const blob=new Blob(chunks,{type:type||"application/octet-stream"});
  return {blob,name,type,ext};
}
async function download(p,id,preview){
  const {blob,name,type,ext}=await fetchFile(p,id);
  if(!preview)return saveBlob(blob,name);
  if(reading?.pane!==p.id||reading.thread!==p.chat.thread)return;
  modal={type:"preview",pane:p.id,name,blob,url:type?URL.createObjectURL(blob):"",
    text:/^(csv|txt|tsv|md|json)$/.test(ext)?await blob.slice(0,16384).text():""};
}
async function uploadFiles(pane,files){
  const ids=[];
  for(const f of files){
    let id="";
    for(let offset=0;offset<f.size;offset+=40960){
      const bytes=new Uint8Array(await f.slice(offset,offset+40960).arrayBuffer());
      ({id}=await post("/api/upload",{id,pane,name:f.name,offset,text:btoa(String.fromCharCode(...bytes))}));
    }
    ids.push(id);
  }
  return ids;
}

function chatHead(p){
  const a=profile(p.profile);
  const quota=usageSummary(a), agent=paneAgentKey(p);
  const identity=agentTile(agent)+sub(accountName(p))+gap+`<small class="mono">${esc(connected?quota:"Reconnecting…")}</small>`;
  const picker=p.chat&&!p.read_only&&p.supports_profiles&&choices(p,agent).length;
  return '<header class="chathead">'+icon(full?"fullscreen":"back",full?"CORNERS_IN":"CARET_LEFT","Back")+
    g("<b>"+clip(paneName(p))+"</b>"+sub([p.project_name,p.branch,p.parent_pane?"Branch":""].filter(Boolean).join(" · ")))+
    '<button class="ic" data-act="latest" id="latest" aria-label="Latest">'+i("CARET_DOWN")+'</button>'+
    icon("more","DOTS_THREE","Session actions")+'</header>'+
    (!full&&p.chat?(picker?B("open-accounts",identity+i("CARET_DOWN"),"identity"):row(identity,"identity")):"");
}
function compose(p){
  if(p.read_only)return row(i("LOCK_SIMPLE")+g("Read-only agent")+(byId(p.parent_pane)?B("focus","Open parent"+i("ARROW_UP_RIGHT"),"chip blue",p.parent_pane):""),"box");
  if(p.prompt)return questionCard(p.prompt,!!p.chat);
  if(p.chat&&!p.chat.draft)return box("Draft unavailable. Check the desktop composer.");
  return (p.chat?'<div id="engine" class="row profile"></div>':'<div id="quick" class="row"></div>')+
    `<div class="composer ${p.chat?"":"shell"}"><div id="shelf"></div><textarea rows="1" id="prompt-input" data-pane="${p.id}" aria-label="Message" placeholder="${p.chat?"Ask anything, @ files, / commands":"Enter a command…"}"></textarea><div id="suggest"></div><div class="row control" id="control"></div></div>`;
}
function updateComposer(p){
  const el=$("prompt-input");
  if(!el)return;
  const d=draftFor(p.id), c=p.chat, files=filesFor.get(p.id)||[];
  merge(d,c?.draft);
  el.readOnly=!!d.sending;
  if(!d.composing&&el.value!==d.text){
    const start=el.selectionStart, end=el.selectionEnd, atEnd=start===end&&end===el.value.length;
    el.value=d.text;
    if(!atEnd&&document.activeElement===el)el.setSelectionRange(start,end);
    patch($("suggest"),"");lookup++;fitInput();
  }
  if(!c){
    patch($("quick"),Object.keys(keys).map(k=>B("key",k,"chip",k)).join(""));
    patch($("control"),gap+icon("send-prompt","ARROW_UP","Send","act"));return;
  }
  const ctx=c.context, pct=ctx.window?Math.min(100,Math.round(ctx.used*100/ctx.window)):null;
  patch($("engine"),B("engine",agentTile(paneAgentKey(p))+clip(c.model_label||c.model||agentName(p))+
    (c.effort?'<span class="muted">· '+esc(c.effort)+'</span>':"")+i("CARET_DOWN"),"engine g")+
    B("budget",`<span class="ring" style="--pct:${pct||0}%"></span>${pct==null?fmtTokens(ctx.used):pct+"%"}`,"budget","","Context usage"));
  patch($("shelf"),(d.conflict?B("conflict","Draft changed on desktop · Review","chip amber"):d.retry?B("sync","Not synced · Retry","chip amber"):"")+
    (c.queued?B("queue",i("QUEUE")+c.queued+(c.queue_paused?" paused":" queued")+i("CARET_UP"),c.queue_paused?"chip amber":"chip blue"):"")+
    (c.draft.local_files?sub(c.draft.local_files+" attachments on desktop"):"")+
    (files.length?row(files.map((f,j)=>B("remove-file",i("FILE")+clip(f.name)+i("X"),"chip",j)).join(""),"attachments"):""));
  const plan=c.mode==="plan", running=busy(p), bypass=c.bypass;
  el.placeholder=c.queued&&c.queue_paused?"Add to the paused queue…":running?"Add a follow-up…":"Ask anything, @ files, / commands";
  patch($("control"),icon("attach","PAPERCLIP","Attach or mention")+
    B("mode",(plan?"Plan":"Agent")+i("CARET_DOWN"),"chip","","Mode",!c.ready||!c.modes.some(m=>m.id==="plan"))+
    (plan?'<span class="chip soft">'+i("LOCK_SIMPLE")+"Read only</span>":
      B("permission",i(bypass?"SHIELD_WARNING":"SHIELD_CHECK")+(bypass?"Bypass":c.mode==="untrusted"?"Strict":"Ask first"),"chip permission"+(bypass?" amber":""),"","Permissions",!c.ready))+
    gap+(running?icon("post","QUEUE","Queue or steer","act")+icon("interrupt","STOP","Stop turn","halt"):c.queued?icon("send-prompt","QUEUE","Queue","act"):icon("send-prompt","ARROW_UP","Send","act")));
}

const tick=yes=>yes?i("CHECK"):"";
const searchBox=hint=>`<label class="field">${i("MAGNIFYING_GLASS")}<input id="search" autocomplete="off" placeholder="${hint}" value="${esc(modal.query)}"></label>`;
const matches=(s,q=modal.query)=>!q||String(s).toLowerCase().includes(q.toLowerCase());
function spawnSheet(){
  const pr=projectList().find(t=>t.id===modal.target);
  if(!pr)return empty("folder","Project unavailable");
  const accounts=state.profiles.filter(a=>accountReady(a)&&normalizeAgent(a.provider)===modal.agent);
  const sessions=(pr.sessions||[]).filter(s=>types.includes(normalizeAgent(s.agent)));
  return row(folder()+g(clip(pr.name))+git(pr.branch),"scope")+
    seg("launch-kind",[["new","New"],["resume","Resume"]],modal.kind||"new")+
    (modal.kind==="resume"?row(lbl("Recent sessions")+gap+icon("refresh","ARROWS_CLOCKWISE","Refresh"))+
      (sessions.map(s=>B("resume",agentTile(s.agent)+g(clip(s.title||s.id)+sub([s.profile,s.age].filter(Boolean).join(" · ")))+i("CARET_RIGHT"),"item",s.id)).join("")||sub("No recent sessions")):
      Object.entries(providers).map(([k,name])=>B("choose",agentTile(k)+g(name)+tick(k===modal.agent),"item",k)).join("")+
      (accounts.length?lbl("Account")+`<select id="account"><option value="">Desktop default</option>${accounts.map(a=>`<option value="${esc(a.id)}" ${a.id===modal.account?"selected":""}>${esc([a.name,usageSummary(a)].filter(Boolean).join(" · "))}</option>`).join("")}</select>`:"")+
      (pr.branch&&!pr.root&&modal.agent!=="shell"?item("worktree","GIT_BRANCH","New worktree","","",i("CARET_RIGHT")):"")+
      row(btn("spawn",modal.agent==="shell"?"Open terminal":"Start "+providers[modal.agent]+" chat","act"),"actions"));
}
function choices(p,agent){
  const ready=new Set(healthyProfilesFor(p));
  return state.profiles.filter(a=>normalizeAgent(a.provider)===agent&&(a.id===p.profile||ready.has(a)));
}
function catalog(p,a){
  return a===p.profile||!a?p.chat.models:profile(a)?.models?.length?profile(a).models:normalizeAgent(profile(a)?.provider)===paneAgentKey(p)?p.chat.models:[];
}
function engineSheet(p){
  const m=modal, same=paneAgentKey(p)===m.agent, moved=p.profile!==m.account;
  const a=profile(m.account), models=catalog(p,m.account), opts=choices(p,m.agent);
  const model=models.find(x=>x.id===m.model), efforts=model?.efforts||[];
  const allowed=same||!!a;
  const list=(m.query?types:[m.agent]).map(k=>{
    const account=m.agent===k?m.account:choices(p,k)[0]?.id;
    if(k!==paneAgentKey(p)&&!account)return "";
    return catalog(p,account).filter(x=>matches(providers[k]+" "+x.label+" "+x.id)).map(x=>
      B("select-model",agentTile(k,20)+g(clip(x.label))+tick(m.agent===k&&x.id===m.model),"item",k+":"+x.id)).join("");
  }).join("");
  return searchBox("Search across providers")+providerTabs("engine-type",m.agent)+
    (!allowed?sub("No available account for this provider."):
    item("profiles","USER_CIRCLE",a?.name||"Desktop default","",usageSummary(a),opts.length?i("CARET_RIGHT"):"",!opts.length)+
    lbl("Model")+'<div id="modelset">'+(list||sub(m.query?"No matching models":"Connect this account to load its catalog."))+'</div>'+
    (efforts.length?lbl("Reasoning effort")+seg("effort",efforts.map(t=>[t,esc(t)]),m.effort):"")+
    (moved?'<p>'+(same?"Keeps the conversation and draft.":"Shares recent context with "+esc(providers[m.agent])+".")+'</p>':"")+
    row(btn("apply",!same?"Hand off to "+providers[m.agent]:moved?"Resume on "+esc(a?.name):"Apply selection","act","",moved?!canSwitch(p):!p.chat.ready||!model),"actions"));
}
async function applyConfig(id,config){
  const p=byId(id), c=p?.chat;
  if(!c||Date.now()>config.until){pendingConfig.delete(id);showToast("Selection expired. Check the active account.");return;}
  if(!c.ready||p.profile!==config.account||paneAgentKey(p)!==config.agent)return;
  pendingConfig.delete(id);
  if(!config.model)return;
  const model=c.models.find(x=>x.id===config.model);
  if(!model){showToast("Model unavailable on this account");return;}
  await input(id,"configure",JSON.stringify([c.driver,p.profile??null,model.id,model.efforts.includes(config.effort)?config.effort:null])).catch(fail);
}
function selectProvider(p,key){
  const same=paneAgentKey(p)===key;
  modal.agent=key;modal.account=same?p.profile:choices(p,key)[0]?.id;
  modal.model=same?p.chat.model:catalog(p,modal.account)[0]?.id;
  modal.effort=same?p.chat.effort:null;
}
function sessionMenu(p){
  const chat=p.chat;
  return item("fullscreen",full?"CORNERS_IN":"CORNERS_OUT",full?"Exit focus":"Focus view")+
    (chat?item("find","MAGNIFYING_GLASS","Find in chat")+item("export","FILE_ARROW_DOWN","Export visible chat", "","Markdown")+
      (!p.read_only&&!p.prompt?item("delegate","GIT_FORK","Delegate a task"):"")+
      (chat.branch_source?item("branch","GIT_FORK","New branch session","","",i("CARET_RIGHT"),!chat.has_turns||busy(p)):""):
      item("history","CLOCK_COUNTER_CLOCKWISE","Scrollback")+item("copy","COPY","Copy output")+item("toggle-wrap","TEXT_ALIGN_LEFT",prefs.wrap?"Disable wrap":"Wrap lines"))+
    (!p.read_only?item("close","X","Close session"):"");
}
function sheet(){
  if(!modal)return "";
  const m=modal, p=m.pane?byId(m.pane):currentPane(), c=p?.chat, d=drafts.get(m.pane);
  const panel=(title,html)=>`<section role="dialog" aria-modal="true" aria-label="${esc(title)}" class="sheet">${row(g("<h2>"+clip(title)+"</h2>")+icon("close-settings","X","Close"))}<div class="scroll">${html}</div></section>`;
  if(m.pane&&!p)return panel("Session closed",sub("Return to Projects."));
  switch(m.type){
    case "agent-detail":return taskDetail(p,m);
    case "spawn":return panel("Session",spawnSheet());
    case "settings":return panel("Settings",settingsSheet());
    case "search":return panel("Search",searchBox("Projects and sessions")+state.projects.filter(t=>matches(t.name)).map(t=>row(folder()+g(clip(t.name))+pencil(t))).join("")+state.panes.filter(x=>matches([x.project_name,paneName(x),x.branch].join(" "))).map(hit).join(""));
    case "events":return panel("Recent activity",(state.alerts||[]).slice().reverse().map(a=>box(sub(a.time+" · "+a.profile)+esc(a.message))).join("")||sub("No recent activity"));
    case "disconnect":return panel("Disconnect?",'<p>Pair again to regain access.</p>'+btn("unpair","Disconnect","danger"));
    case "close":return panel("Close session?",'<p>'+esc(paneName(p))+' will close on desktop too.</p>'+btn("confirm-close","Close session","danger"));
    case "delegate":return panel("Delegate a task",sub("Parent · "+paneName(p))+lbl("Task")+
      '<textarea class="field" rows="3" id="task" placeholder="What should the agent do?">'+esc(m.task)+'</textarea>'+
      lbl("Provider")+providerTabs("delegate-type",m.agent)+row(i("WARNING")+"Shared folder · Full access","amber item")+
      "<p>Review the request in the parent chat before sending it.</p>"+btn("prepare","Prepare draft","act"));
    case "more":return panel("Session actions",sessionMenu(p));
    case "engine":return panel("Model & account",engineSheet(p));
    case "profiles":return panel("Choose account",accountPicker(p,m));
    case "confirm":return panel("Change account?",'<p>'+esc(m.agent===paneAgentKey(p)?"Resume this conversation":"Share recent context")+" on "+esc(profile(m.account)?.name)+"?</p>"+btn("commit-config","Continue","act"));
    case "mode":return panel("Mode",c.modes.filter(x=>!x.bypass&&x.id!=="untrusted").map(x=>item("set-mode",x.id==="plan"?"MAP_TRIFOLD":"LIGHTNING",x.id==="plan"?"Plan":"Agent",x.id,"",tick(x.id===c.mode))).join(""));
    case "permission":return panel("Permissions",c.modes.filter(x=>x.id!=="plan").map(x=>item(x.bypass?"bypass":"set-mode",x.bypass?"SHIELD_WARNING":"SHIELD_CHECK",x.bypass?"Bypass":x.id==="untrusted"?"Strict":"Ask first",x.id,"",tick(x.id===c.mode))).join(""));
    case "bypass":return panel("Enable bypass?",'<p>Tools can edit files and run commands on your computer without asking. Only use this in trusted projects.</p>'+btn("allow-bypass","Enable bypass","danger"));
    case "post":return panel("Follow up",item("send-prompt","QUEUE","Queue","", "Send after this turn")+(c.steer&&!filesFor.has(p.id)?item("steer","LIGHTNING","Steer","","Guide the current turn"):""));
    case "queue":return panel(c.queue_paused?"Queue paused":"Queue",(c.resume_queue?btn("resume-queue","Resume queue","act",c.resume_queue):"")+c.queue.map((v,j)=>row(g(esc(v||"Attachment"))+(c.editable_queue[j]?icon("edit-queue","PENCIL_SIMPLE","Edit queued prompt","",j):"")+(!v.endsWith("…")?icon("unqueue","X","Remove","",j):""),"item")).join("")||sub("Queue empty"));
    case "budget":return panel("Context usage",box(row(g("Current context")+clip(fmtTokens(c.context.used)+" / "+(c.context.window?fmtTokens(c.context.window):"—")))+row(g("Session tokens")+clip(fmtTokens(c.context.total))))+btn("compact","Compact context","", "",!c.ready||!!d.text));
    case "attach":return panel("Add context",item("pick-files","PAPERCLIP","Attach files","","Up to 8 files · 12 MB total")+item("insert","AT","Mention project file","@")+item("insert","COMMAND","Commands","/"));
    case "preview":return panel(m.name,(m.url?(m.blob.type==="application/pdf"?`<iframe class="report" src="${m.url}" title="PDF"></iframe>`:`<img class="report" src="${m.url}" alt="${esc(m.name)}">`):m.text?"<pre>"+esc(m.text)+"</pre>":sub("Download to view this file."))+btn("save","Download","act"));
    case "history":return panel("Scrollback",'<pre class="terminal wrap">'+renderTerminalHtml(m.history||"Loading…",true)+'</pre>');
    case "conflict":return panel("Review draft",lbl("Desktop")+box(esc(d.conflict?.text))+lbl("This device")+box(esc(d.text))+btn("keep-remote","Use desktop draft","act")+btn("keep-local","Keep this device’s draft"));
    case "worktree":return panel("New worktree",'<p>Start a new session from HEAD in '+esc(projectList().find(x=>x.id===m.target)?.name||"project")+'.</p><input id="branch-name" placeholder="Branch name">'+btn("create-worktree","Create worktree","act"));
    case "find":return panel("Find in chat",searchBox("Search loaded messages")+reading.items.filter(x=>x.text&&matches(x.text)).map(x=>item("jump","CHAT_CIRCLE",x.text.slice(0,110),x.id)).join(""));
    default:return "";
  }
}

let rendered="", lastSheet=null, lookup=0;
function render(){
  if(!state){
    if(lastSheet?.url)URL.revokeObjectURL(lastSheet.url);
    lastSheet=null;
    rendered="";
    reading=null;observeImages(null);
    root.innerHTML=!token?pairingScreen():empty("notch",reconnecting?"Reconnecting…":"Connecting…")+btn("unpair","Use a different pairing code");
    return;
  }
  const p=currentPane(), live=tab==="live"&&p, key=live?"pane-"+p.id:tab, fresh=rendered!==key;
  if(fresh){
    if(!live){reading=null;observeImages(null);}
    rendered=key;
    root.innerHTML='<div id="screen">'+(live?
      '<div id="header"></div><main id="term-body"></main><footer id="dock"></footer>':
      '<div id="header"></div><main id="list"></main><nav class="bnav"></nav>')+'</div><div id="overlay"></div>';
    if(live)$("term-body").onscroll=event=>{
      scrollState();
      const feed=event.currentTarget;
      if(feed.scrollTop<96&&feed.scrollHeight>feed.clientHeight+96&&!reading?.failed)earlier();
    };
  }
  if(live){
    mergeTail(p);
    patch($("header"),chatHead(p));
    const feed=$("term-body"), follow=fresh||feed.scrollHeight-feed.scrollTop-feed.clientHeight<65;
    feed.className=p.chat?"chat":"terminal"+(prefs.wrap?" wrap":"");
    const notice=(p.rate_limit?box(esc(p.rate_limit.reason)+(!p.read_only?B("dismiss_limit","Dismiss limit","chip blue",p.id):"")):"");
    const content=p.chat?chatBody(p)+(p.chat.error&&!busy(p)&&!p.read_only?btn("retry","Retry"):""):renderTerminalHtml(p.output,prefs.wrap);
    if(patch(feed,notice+content,p.chat?.thread))observeImages(feed,p);
    patch($("dock"),compose(p),p.prompt?.id||key);
    updateComposer(p);
    if(follow)feed.scrollTop=feed.scrollHeight;
    scrollState();
    // Tool-only pages can collapse to a single line with no room to scroll.
    if(reading?.older&&!reading.failed&&feed.scrollHeight<=feed.clientHeight)earlier();
  }else{
    patch($("header"),topBar());
    $("list").className=tab==="projects"?"":"pad";
    patch($("list"),tab==="projects"?projects():tab==="inbox"?inbox():accounts());
    patch(root.querySelector(".bnav"),nav());
  }
  if(lastSheet?.url&&lastSheet!==modal)URL.revokeObjectURL(lastSheet.url);
  const overlay=$("overlay"), focus=document.activeElement, query=focus?.id==="search", pos=focus?.selectionStart;
  const sy=overlay.querySelector(".scroll")?.scrollTop||0;
  $("screen").inert=!!modal;
  const sameSheet=overlay._key===modal?.type;
  if(patch(overlay,sheet(),modal?.type)){
    if(lastSheet===modal&&modal&&sameSheet){
      overlay.querySelector(".scroll").scrollTop=sy;
      if(query&&$("search")){$("search").focus();$("search").setSelectionRange(pos,pos);}
    }else if($("search")&&modal?.type!=="engine")$("search").focus();
  }
  lastSheet=modal;
}
function updateUI(){render();}
function activate(id){
  if(!byId(id))return;
  if(tab!=="live")previous=tab;
  tab="live";selectedPaneId=Number(id);modal=opening=null;full=false;
}
function suggest(el){
  const token=++lookup, pane=Number(el.dataset.pane);
  const match=el.value.slice(0,el.selectionStart).match(/(?:^|\s)([@/$])([^\s]*)$/);
  patch($("suggest"),"");
  if(!match)return;
  const [,prefix,q]=match;
  function list(values){
    if(token!==lookup||$("prompt-input")!==el)return;
    patch($("suggest"),values.slice(0,8).map(v=>item("completion",prefix==="@"?"FILE":"COMMAND",v,v,"","")).join(""));
  }
  if(prefix!=="@"){
    list(byId(pane).chat.commands.filter(x=>x.trigger_prefix===prefix&&matches(x.name,q)).map(x=>prefix+x.name));return;
  }
  async function fetchList(n){
    if(token!==lookup||$("prompt-input")!==el)return;
    const result=await post("/api/draft",{pane,operation:"files",text:q});
    if(result.loading&&n)setTimeout(()=>fetchList(n-1).catch(fail),350);
    else list((result.files||[]).map(x=>"@"+x));
  }
  setTimeout(()=>fetchList(4).catch(fail),180);
}
async function launch(resume){
  let {target,agent,account}=modal;
  const pr=projectList().find(x=>x.id===target);
  const saved=resume!=null?pr?.sessions?.find(s=>String(s.id)===resume):null;
  if(resume!=null&&!saved)return;
  if(saved)agent=normalizeAgent(saved.agent);
  if(saved?.live_pane&&byId(saved.live_pane)){activate(saved.live_pane);return;}
  opening={project:target,agent,before:new Set(state.panes.map(p=>p.id)),until:Date.now()+15000};
  const body={project_id:target,agent,profile_id:saved?saved.profile||null:account||null};
  if(saved)body.session_id=saved.id;
  try{
    await post(saved?"/api/session/resume":"/api/pane/spawn",body);
    modal=null;previous="projects";selectOpenedPane();showToast(saved?"Resume requested":"Session requested");
  }catch(e){opening=null;throw e;}
}
async function action(button){
  const {act,id}=button.dataset;
  const p=modal?.pane?byId(modal.pane):currentPane();
  const pane=p?.id;
  if(act==="tab"){tab=button.dataset.tab;modal=opening=null;full=false;}
  else if(act==="focus")activate(id);
  else if(act==="open-link"){
    await input(pane,"open_link",button.dataset.url);
    showToast("Sent to TernaryCode Browser");
  }
  else if(act==="agent-detail"&&p?.chat?.agents?.some(a=>a.key===id))modal={type:act,pane,thread:p.chat.thread,key:id};
  else if(act==="open-settings")modal={type:"settings"};
  else if(act==="close-settings")modal=null;
  else if(act==="open-spawn")openSpawn(id||p?.project_id);
  else if(act==="refresh")refreshSessions(projectList().find(t=>t.id===modal.target));
  else if(act==="choose"){modal.agent=id;modal.account="";}
  else if(act==="spawn"||act==="resume")await launch(act==="resume"?id:null);
  else if(act==="more"||act==="close"||act==="disconnect")modal={type:act,pane};
  else if(act==="confirm-close"){
    await post(`/api/pane/${pane}/close`);modal=null;drafts.delete(pane);
  }else if(act==="copy-block"){
    const block=button.closest(".rich-block"), table=block.querySelector("table");
    copyText(table?[...table.rows].map(r=>[...r.cells].map(c=>c.textContent).join("\t")).join("\n"):block.querySelector("pre").textContent);
    return;
  }else if(act==="copy"){
    const message=reading?.items.find(m=>String(m.id)===id);
    copyText(message?.text||p.output);modal=null;
  }else if(act==="history"){
    const current={type:"history",pane};
    modal=current;render();
    const data=await api(`/api/pane/${pane}/history?lines=2000`);
    if(modal===current){
      current.history=data.text||p.output||"No history available.";
      patch($("overlay"),sheet());
      const el=root.querySelector(".sheet");el.scrollTop=el.scrollHeight;
    }
  }else if(act==="toggle-theme"){prefs.theme=prefs.theme==="dark"?"light":"dark";savePrefs();}
  else if(act==="toggle-wrap"){prefs.wrap=!prefs.wrap;savePrefs();}
  else if(act==="larger"||act==="smaller"){
    prefs[id]=Math.min(22,Math.max(id==="chatSize"?12:9,prefs[id]+(act==="larger"?1:-1)));savePrefs();
  }else if(act==="unpair"){clearAuth(false);return;}
  else if(act==="fullscreen"){full=!full;modal=null;}
  else if(act==="key")await input(pane,"",keys[id],false);
  else if(act==="send-prompt"||act==="steer"){modal=null;render();await send(act==="steer"?"steer":"send");return;}
  else if(act==="earlier")return earlier();
  else if(act==="latest"){$("term-body").scrollTop=$("term-body").scrollHeight;return;}
  else if(act==="provider")provider=id;
  else if(act==="seen"||act==="dismiss_limit"){await input(Number(id||pane),act);modal=null;}
  else if(act==="interrupt"||act==="retry")await input(pane,act);
  else if(act==="implement")await input(pane,act,p.chat.proposal??p.chat.plan.map((s,i)=>(i+1)+". "+s.label).join("\n"));
  else if(["answer","cancel-answer","submit-answer"].includes(act)){
    const q=$("question");
    const payload={prompt_id:q.dataset.question,cancel:act==="cancel-answer"};
    if(act==="answer")payload.option=Number(id);
    if(act==="submit-answer"){
      const values=Array.from(q.querySelectorAll("input:checked"),e=>Number(e.value));
      if(values.length)payload.checked=values;
      if($("write-in")?.value.trim())payload.text=$("write-in").value.trim();
      if(!values.length&&!payload.text){showToast("Enter or select an answer");return;}
    }
    await post(`/api/pane/${pane}/answer`,payload);
  }
  else if(act==="back"){tab=previous;full=false;opening=null;}
  else if(act==="fold"||act==="group"){
    const key=act==="fold"?+id:id;
    if(folded.has(key))folded.delete(key);else folded.add(key);
  }
  else if(act==="launch-kind")modal.kind=id;
  else if(act==="seen-all"){
    for(const x of state.panes.filter(x=>attn(x)&&!x.prompt&&!x.read_only&&!x.rate_limit))await input(x.id,"seen");
  }
  else if(["events","search","find","budget","attach","permission","post","queue","conflict","mode"].includes(act))modal={type:act,pane,query:""};
  else if(act==="engine"||act==="open-accounts"){
    modal={type:act==="engine"?"engine":"profiles",pane,query:""};
    selectProvider(p,paneAgentKey(p));
  }
  else if(act==="engine-type"){selectProvider(p,id);modal.query="";}
  else if(act==="profiles")modal.type="profiles";
  else if(act==="account"){
    modal.type="engine";modal.account=id;
    const models=catalog(p,id);
    if(!models.some(x=>x.id===modal.model)){modal.model=models[0]?.id;modal.effort=null;}
  }
  else if(act==="select-model"){
    const k=id.slice(0,id.indexOf(":"));
    if(k!==modal.agent)selectProvider(p,k);
    modal.model=id.slice(k.length+1);modal.query="";
  }
  else if(act==="effort")modal.effort=id;
  else if(act==="apply"&&modal.account!==p.profile)modal.type="confirm";
  else if(act==="apply"||act==="commit-config"){
    const config={...modal,until:Date.now()+45000};
    if(p.profile!==config.account)await post("/api/pane/"+pane+"/switch-profile",{profile_id:config.account});
    pendingConfig.set(pane,config);modal=null;
    await applyConfig(pane,config);
  }
  else if(act==="set-mode"){await input(pane,"mode",id);modal=null;}
  else if(act==="bypass")modal={type:"bypass",pane,id,driver:p.chat.driver};
  else if(act==="allow-bypass"){await input(pane,"confirm-bypass",JSON.stringify([modal.driver,modal.id]));modal=null;}
  else if(act==="branch"){
    opening={project:p.project_id,agent:paneAgentKey(p),before:new Set(state.panes.map(x=>x.id)),until:Date.now()+15000};
    await input(pane,"branch");modal=null;
  }
  else if(act==="worktree")modal.type="worktree";
  else if(act==="create-worktree"){
    const name=$("branch-name").value.trim();
    if(!/^[a-z0-9_][a-z0-9_.-]*$/i.test(name)||name.includes("..")){showToast("Check the branch name");return;}
    await post("/api/project/worktree",{project_id:modal.target,agent:modal.agent,profile_id:modal.account||null,worktree:name});
    modal=null;tab="projects";showToast("Worktree requested");
  }
  else if(act==="delegate")modal={type:"delegate",pane,agent:paneAgentKey(p),task:""};
  else if(act==="delegate-type"){modal.task=$("task").value;modal.agent=id;}
  else if(act==="prepare"){
    const task=$("task").value.trim();
    if(!task){showToast("Describe the task first");return;}
    const request="Use TernaryCode agent_spawn to delegate this task to "+providers[modal.agent]+". Handle clarifications here, then report the result. "+task;
    modal=null;render();
    const el=$("prompt-input");
    if(el){el.value+=(el.value?"\n":"")+request;el.focus();edited(el);}
  }
  else if(act==="compact"){
    modal=null;render();const el=$("prompt-input");
    if(el&&!el.value){el.value="/compact";edited(el);await send();}
  }
  else if(act==="edit-queue"){
    const d=draftFor(pane);
    if(d.flight)await d.flight;
    if(d.conflict||d.dirty){showToast("Sync the current draft first");return;}
    const data=await post("/api/draft",{pane,version:d.version,text:JSON.stringify([+id,p.chat.queue[+id]]),operation:"edit-queue"});
    if(data.draft)merge(d,data.draft);else showToast("Queue changed. Check the desktop.");
    modal=null;
  }
  else if(act==="resume-queue"){await input(pane,"resume-queue",id);modal=null;}
  else if(act==="unqueue"){await input(pane,"unqueue",JSON.stringify([+id,p.chat.queue[+id]]));}
  else if(act==="jump"){modal=null;render();$("msg-"+id)?.scrollIntoView({block:"center"});return;}
  else if(act==="export"){
    const md=reading.items.map(x=>"## "+x.role+"\n\n"+x.text).join("\n\n");
    saveBlob(new Blob([md],{type:"text/markdown"}),"chat-"+pane+".md");modal=null;
  }
  else if(act==="download"||act==="preview")await download(p,id,act==="preview");
  else if(act==="save")saveBlob(modal.blob,modal.name);
  else if(act==="pick-files"){
    const picker=document.createElement("input");picker.type="file";picker.multiple=true;
    picker.accept=".png,.jpg,.jpeg,.gif,.webp,.pdf,.csv,.tsv,.txt,.md,.json,.zip,.doc,.docx,.xlsx,.xls,.pptx,.mp3,.mp4,.wav,.mov,.html,.svg";
    picker.onchange=()=>{
      if(!state||!byId(pane))return;
      const list=[...(filesFor.get(pane)||[]),...picker.files];
      if(list.length>8||list.some(f=>!f.size)||list.reduce((a,f)=>a+f.size,0)>12582912){showToast("Choose up to 8 non-empty files, 12 MB total.");return;}
      filesFor.set(pane,list);render();
    };
    modal=null;picker.click();
  }
  else if(act==="remove-file"){
    const files=filesFor.get(pane);files.splice(+id,1);if(!files.length)filesFor.delete(pane);
  }
  else if(act==="insert"||act==="completion"){
    modal=null;render();
    const el=$("prompt-input"), before=el.value.slice(0,el.selectionStart);
    const trigger=act==="completion"?before.match(/[@/$]\S*$/)?.[0]:"";
    el.setRangeText((!trigger&&/\S$/.test(before)?" ":"")+id+(trigger?" ":""),el.selectionStart-(trigger?.length||0),el.selectionEnd,"end");
    el.focus();edited(el);
  }
  else if(act==="sync")await writeDraft(pane);
  else if(act==="keep-local"||act==="keep-remote"){
    const d=draftFor(pane);
    if(d.conflict)accept(d,d.conflict,act==="keep-local");
    if(d.dirty)schedule(pane,d);
    modal=null;
  }
  render();
}
function fail(error){showToast(error.message||"Connection failed");}
root.addEventListener("submit",e=>{
  e.preventDefault();
  if(e.target.id==="pair-form")doPair($("p-code").value,$("p-name").value);
});
root.addEventListener("click",e=>{
  if(e.target.id==="overlay"){modal=null;render();return;}
  const b=e.target.closest("button[data-act]");
  if(!b||b.disabled||b.dataset.pending)return;
  b.dataset.pending="true";
  action(b).catch(fail).finally(()=>delete b.dataset.pending);
});
root.addEventListener("input",e=>{
  const el=e.target;
  if(el.id==="prompt-input")edited(el);
  if(el.id==="task"&&modal)modal.task=el.value;
  if(el.id==="search"){modal.query=el.value;render();}
});
root.addEventListener("compositionstart",e=>{
  if(e.target.id==="prompt-input")draftFor(+e.target.dataset.pane).composing=true;
});
root.addEventListener("compositionend",e=>{
  if(e.target.id==="prompt-input"){
    const el=e.target,d=draftFor(+el.dataset.pane);d.composing=false;edited(el);
    if(d.next){merge(d,d.next);d.next=null;render();}
  }
});
root.addEventListener("change",e=>{if(e.target.id==="account")modal.account=e.target.value;});
document.addEventListener("keydown",e=>{
  if(e.isComposing)return;
  if(e.key==="Escape"&&(modal||full)){if(modal)modal=null;else full=false;render();return;}
  if(e.key==="Enter"&&e.target.id==="prompt-input"&&!e.shiftKey&&(!matchMedia("(pointer:coarse)").matches||e.metaKey||e.ctrlKey)){
    e.preventDefault();send().catch(fail);
  }
});
document.addEventListener("visibilitychange",()=>{
  if(document.visibilityState==="hidden"){
    for(const [id,d] of drafts)if(d.dirty&&!d.composing)writeDraft(id).catch(fail);
  }
});
function viewport(){
  const v=window.visualViewport;
  if(!v||v.scale!==1)return;
  document.body.style.height=v.height+"px";document.body.style.transform="translateY("+v.offsetTop+"px)";
}
window.visualViewport?.addEventListener("resize",viewport);
window.visualViewport?.addEventListener("scroll",viewport);
viewport();
if(urlPair)doPair(urlPair,draftName);
else{render();if(token)startLive();}
