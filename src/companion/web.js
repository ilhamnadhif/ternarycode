// Paired Companion UI. Embedded by src/companion.rs.
const icons={"ARROWS_CLOCKWISE": "\ue094", "ARROWS_LEFT_RIGHT": "\ue0a0", "ARROWS_SPLIT": "\ued3c", "ARROW_BEND_UP_RIGHT": "\ue026", "ARROW_CLOCKWISE": "\ue036", "ARROW_COUNTER_CLOCKWISE": "\ue038", "ARROW_DOWN": "\ue03e", "ARROW_RIGHT": "\ue06c", "ARROW_UP": "\ue08e", "ARROW_UP_RIGHT": "\ue092", "AT": "\ue0ac", "CARET_DOWN": "\ue136", "CARET_LEFT": "\ue138", "CARET_RIGHT": "\ue13a", "CARET_UP": "\ue13c", "CHATS": "\ue17c", "CHAT_CIRCLE": "\ue168", "CHAT_CIRCLE_DOTS": "\ue16c", "CHECK": "\ue182", "CHECKS": "\ue53a", "CHECK_CIRCLE": "\ue184", "CIRCLE": "\ue18a", "CLOCK": "\ue19a", "CLOCK_COUNTER_CLOCKWISE": "\ue1a0", "COMMAND": "\ue1c4", "COPY": "\ue1ca", "CORNERS_IN": "\ue1ce", "CORNERS_OUT": "\ue1d0", "DESKTOP": "\ue560", "DOTS_THREE": "\ue1fe", "DOWNLOAD_SIMPLE": "\ue20c", "EYE": "\ue220", "FILE": "\ue230", "FILE_ARROW_DOWN": "\ue232", "FILE_PDF": "\ue702", "FOLDER": "\ue24a", "FOLDERS": "\ue260", "GEAR_SIX": "\ue272", "GITHUB_LOGO": "\ue576", "GIT_BRANCH": "\ue278", "GIT_DIFF": "\ue27c", "GIT_FORK": "\ue27e", "HASH": "\ue2a2", "IMAGE": "\ue2ca", "LIGHTNING": "\ue2de", "LINK": "\ue2e2", "LIST_CHECKS": "\ueadc", "LOCK_SIMPLE": "\ue308", "MAGNIFYING_GLASS": "\ue30c", "MAP_TRIFOLD": "\ue31a", "MINUS": "\ue32a", "MOON": "\ue330", "NOTE_PENCIL": "\ue34c", "PAPERCLIP": "\ue39a", "PAPER_PLANE_TILT": "\ue398", "PAUSE": "\ue39e", "PENCIL_SIMPLE": "\ue3b4", "PLUG": "\ue946", "PLUS": "\ue3d4", "PLUS_CIRCLE": "\ue3d6", "QUEUE": "\ue6ac", "SHIELD_CHECK": "\ue40c", "SHIELD_WARNING": "\ue412", "STOP": "\ue46c", "TABLE": "\ue476", "TERMINAL_WINDOW": "\ueae8", "TEXT_ALIGN_LEFT": "\ue484", "TRAY": "\ue4aa", "TREE_STRUCTURE": "\ue67c", "USERS_THREE": "\ue68e", "USER_CIRCLE": "\ue4c4", "WARNING": "\ue4e0", "WARNING_CIRCLE": "\ue4e2", "WIFI_SLASH": "\ue4f2", "X": "\ue4f6", "X_CIRCLE": "\ue4f8"};
const providers = {codex:"Codex", claude:"Claude Code", antigravity:"Antigravity", opencode:"OpenCode", copilot:"GitHub Copilot", shell:"Shell"};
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
const busy = p => !!(p.chat?.steer || p.activity?.working || p.status === "running");
const empty = (svg,title,desc="") => `<div class="empty">${ic(svg)}<h2>${esc(title)}</h2>${esc(desc)}</div>`;
const post = (path,payload={}) => api(path,{method:"POST",body:JSON.stringify(payload)});
const input = (pane,action,text="",enter=false) => post(`/api/pane/${pane}/input`,{action,text,enter});
const projectList = () => state.projects.flatMap(p=>[p,...(p.worktrees||[]).map(w=>({...w,name:p.name+" / "+w.name,root:p.id}))]);
function resetWorkspace(){
  modal=opening=selectedPaneId=null;
  for(const d of drafts.values())clearTimeout(d.timer);
  drafts.clear();filesFor.clear();folded.clear();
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
  const same=reading?.pane===p.id&&reading.thread===c.thread;
  const expanded=same?reading.expanded:new Map();
  const previous=same?new Map(reading.items.slice(-60).map(m=>[m.id,m])):null;
  const tail=c.items.map(m=>{
    const detail=expanded.get(m.id);
    if(detail&&m.expandable&&detail.text.startsWith(m.text.slice(0,-1)))return detail;
    expanded.delete(m.id);
    const old=previous?.get(m.id);
    if(old&&old.role===m.role&&old.text===m.text&&renderedMessages.has(old)&&
        JSON.stringify(old.outputs)===JSON.stringify(m.outputs)){
      renderedMessages.set(m,renderedMessages.get(old));
    }
    return m;
  });
  if(same&&c.older){
    const start=reading.items.findIndex(m=>m.id===c.items[0]?.id);
    if(start>=0){
      reading.items=reading.items.slice(0,start).concat(tail);
      return;
    }
  }
  reading={pane:p.id,thread:c.thread,expanded,items:tail,older:c.older};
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
    g(clip(agentTitle(a))+'<small>'+esc(a.workspace||a.kind||providers[normalizeAgent(a.provider)])+
    ' · '+agentState(a)+'</small>')+i("CARET_RIGHT"),"task-row",a.key)).join("");
  if(tasks.length===1)return rows;
  return '<details class="team" data-keep="agents-'+esc(tasks[0].key)+'"'+(done===tasks.length?"":" open")+'><summary>'+
    ic("right","s14 arrow")+'Delegated tasks · '+done+' of '+tasks.length+' completed</summary>'+rows+'</details>';
}
function taskDetail(p,m){
  const all=p.chat?.thread===m.thread?p.chat.agents||[]:[];
  const tasks=m.pages?.includes(m.key)?m.pages.map(k=>all.find(a=>a.key===k)).filter(Boolean):all;
  const index=tasks.findIndex(a=>a.key===m.key), task=tasks[index], n=tasks.length;
  const nav=task&&n>1?'<small class="mono">'+(index+1)+' / '+n+'</small>'+
    B("agent-detail",i("CARET_LEFT"),"ic",tasks[index-1]?.key,"Previous task",index===0)+
    B("agent-detail",i("CARET_RIGHT"),"ic",tasks[index+1]?.key,"Next task",index===n-1):"";
  const bar=(m.back?icon("close-settings","CARET_LEFT","Back to agents"):"")+i("LOCK_SIMPLE")+g("Read only")+nav+
    icon(m.back?"exit-agents":"close-settings","X","Back to chat");
  let summary="",body="";
  if(task){
    const provider=providers[normalizeAgent(task.provider)]||task.provider;
    const parent=all.find(a=>a.key===task.parent_key);
    const meta=[agentMeta(task),task.model,task.tokens!=null?fmtTokens(task.tokens)+" tokens":task.usage].filter(Boolean).join(" · ");
    const turn=(fromParent,text)=>!text?"":fromParent?
      '<div class="row by parent"><span class="small">Main session</span>'+esc(agentName(p))+agentTile(paneAgentKey(p),17)+'</div><div class="bubble user">'+markdown(text)+'</div>':
      '<article class="answer"><div class="row by">'+agentTile(task.provider,17)+esc(provider)+'</div>'+markdown(text)+'</article>';
    summary='<div class="task-summary"><h2>'+esc(agentTitle(task))+'</h2>'+
      row(agentState(task)+'<small>'+esc(meta)+'</small>')+'</div>';
    body=(parent?B("agent-detail",i("CARET_LEFT")+esc(agentTitle(parent)),"task-row",parent.key):"")+
      (task.branch?row(i("GIT_BRANCH")+clip(task.branch),"mono"):"")+
      (task.visibility?'<small>'+esc(task.visibility)+'</small>':"")+
      (task.history||[]).map(([parent,text])=>turn(parent,text)).join("")+turn(true,task.brief);
    if(task.activity?.length)body+='<details class="steps" data-keep="activity-'+esc(task.key)+'"'+(task.tone==="live"?" open":"")+'><summary>'+
      ic("right","s14 arrow")+task.activity.length+(task.activity.length===1?" step":" steps")+'</summary><ol class="task-steps">'+task.activity.map(step=>
      '<li class="'+(step.failed?"issue":step.running?"working":"")+'">'+
      i(step.failed?"WARNING":step.running?"CLOCK":"CHECK")+'<span>'+esc(step.label)+'</span></li>').join("")+'</ol></details>';
    body+=turn(false,task.question)+turn(true,task.answer)+turn(false,task.response);
    if(task.report && task.report!==task.question)body+=task.response?
      '<article class="answer"><small>Report</small>'+markdown(task.report)+'</article>':turn(false,task.report);
    if(task.partial)body+='<small>Partial report. Open the main session on desktop for more.</small>';
    if(!body)body=sub(taskPending(task)?"Waiting for the first update…":"No report was provided.");
  }else body=sub("This task is no longer available.");
  return '<section role="dialog" aria-modal="true" aria-label="Agent activity" class="sheet task-detail">'+
    row(bar,"task-bar")+summary+'<div class="scroll">'+body+'</div></section>';
}
function chatRows(p,notice){
  const c=p.chat, items=reading.items, rows=[];
  const intro=[notice];
  const groups=new Map();
  for(const task of c.agents||[]){
    if(!groups.has(task.anchor))groups.set(task.anchor,[]);
    groups.get(task.anchor).push(task);
  }
  if(reading.older)intro.push(`<button id="earlier" data-act="earlier">${reading.loading?"Loading…":reading.failed?"Retry loading earlier messages":"Load earlier messages"}</button>`);
  // A known anchor may still be on an older page. Render it only with its message.
  const earlier=[...groups].filter(([anchor])=>anchor==null||(!reading.older&&!items.some(m=>m.id===anchor))).flatMap(([,tasks])=>tasks);
  if(earlier.length)intro.push('<small>Earlier tasks</small>'+taskRows(earlier));
  if(intro.some(Boolean))rows.push(["intro",intro.join("")]);
  for(let index=0;index<items.length;index++){
    const m=items[index],parts=[];
    parts.push(`<span id="msg-${m.id}"></span>`);
    if(m.role==="user"){
      parts.push(`<div class="bubble user">${messageBody(m)}${messageFiles(m)}</div>`);
      if(groups.has(m.id)){parts.push(taskRows(groups.get(m.id)));groups.delete(m.id);}
    }else if(m.role==="assistant"){
      const stats=[m.model,m.ms?Math.round(m.ms/100)/10+"s":"",m.tokens?fmtTokens(m.tokens)+" tok":""].filter(Boolean).join(" · ");
      // Only the turn's last reply gets metrics. Restored transcripts can lack
      // metrics, so also recognize a completed reply at a turn boundary.
      const final=m.done&&(m.tokens!=null||items[index+1]?.role==="user"||
        (index===items.length-1&&!busy(p)&&!c.error));
      parts.push('<article class="answer'+(final?' final':'')+'">'+messageBody(m)+
        (m.expandable?B("expand-reply","Read more"+i("CARET_DOWN"),"chip blue",m.id):"")+messageFiles(m)+
        row(g(sub(stats||agentName(p)))+icon("copy","COPY","Copy response","copy",m.id),"byline")+'</article>');
    }else if(m.role==="tool"){
      const tools=[m];
      while(items[index+1]?.role==="tool")tools.push(items[++index]);
      const last=tools.at(-1), errors=tools.filter(x=>x.state==="failed").length;
      parts.push(`<details class="steps" data-keep="tools-${m.id}"><summary>${ic("right","s14 arrow")}${errors?`<span class="warn">${errors} failed · </span>`:""}${tools.length} step${tools.length===1?"":"s"} · <span class="clip">${esc(last.text)}</span></summary>
        ${tools.map(t=>`<div class="tool"><span class="${stInfo(t.state)[1]}">${esc(t.text)}</span> <span class="mono">${esc(t.target)}</span>${t.diff?diffView(t.diff):""}</div>`).join("")}</details>`);
    }else parts.push(`<div class="note ${m.role==="error"?"error":""}">${esc(m.text)}</div>`);
    rows.push([m.id,parts.join("")]);
  }
  const parts=[];
  if(c.plan.length||c.proposal){
    parts.push(`<details class="box" id="plan" data-keep="plan" open><summary>${ic("right","s14 arrow")}<b>Plan</b>${c.plan.length?`<span class="muted">${c.plan.filter(s=>s.status==="done").length} / ${c.plan.length}</span>`:""}</summary>
      ${markdown(c.proposal)}${c.plan.map(s=>`<div class="row">${ic(stInfo(s.status)[0],"s14 "+stInfo(s.status)[1])}${esc(s.label)}</div>`).join("")}
      ${c.can_implement&&!p.read_only?'<button class="btn" data-act="implement">Implement plan</button>':""}</details>`);
  }
  if(c.error&&items.at(-1)?.text!==c.error)parts.push(`<div class="note error">${esc(c.error)}</div>`);
  if(busy(p))parts.push(`<div class="row small"><span class="spin"></span>Working…</div>`);
  if(!rows.length&&!parts.length)parts.push(`<div class="empty">${agentTile(paneAgentKey(p))}<h2>${esc(agentName(p))}</h2>${esc(p.activity?.label||p.project_name)}</div>`);
  if(c.error&&!busy(p)&&!p.read_only)parts.push(btn("retry","Retry"));
  if(parts.length)rows.push(["footer",parts.join("")]);
  return rows;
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
  modal={type:"spawn",target:pr.id,agent:types.includes(agent)?agent:"codex",account:""};
  refreshSessions(pr);
}
function refreshSessions(pr){
  post(`/api/project/${pr.root||pr.id}/sessions/refresh`).catch(()=>showToast("Couldn't refresh sessions"));
}
function settingsSheet(){
  const size=(key,title)=>`<div class="spread">${title}<div class="row"><button class="btn" data-act="smaller" data-id="${key}" aria-label="Decrease ${title}">−</button><span class="mono">${prefs[key]}px</span><button class="btn" data-act="larger" data-id="${key}" aria-label="Increase ${title}">+</button></div></div>`;
  return `<div class="stack">
    ${size("chatSize","Chat text")}${size("fontSize","Terminal text")}
    <div class="spread">Wrap terminal lines<button class="btn" data-act="toggle-wrap">${prefs.wrap?"On":"Off"}</button></div>
    </div>`;
}
// Refresh results and buttons around a sheet input without detaching it.
// Refocusing a replaced input can close the phone keyboard or commit an IME
// composition in the middle of a word.
function patchSheetInput(el,html){
  const input=el.querySelector("#search,#edit-text,#branch-name");
  if(!input)return false;
  const template=document.createElement("template");
  template.innerHTML=html;
  const next=template.content.querySelector("#"+input.id);
  if(!next)return false;
  const row=input.closest(".field")||input, replacement=next.closest(".field")||next;
  if(!row.parentElement.matches(".scroll")||!replacement.parentElement.matches(".scroll"))return false;
  if(input.id==="search"&&!input.composing&&input.value!==next.value)input.value=next.value;
  input.readOnly=next.readOnly;
  const title=template.content.querySelector(".sheet-title");
  if(title)el.querySelector(".sheet-title").replaceWith(title);
  while(row.nextSibling)row.nextSibling.remove();
  while(replacement.nextSibling)row.parentElement.append(replacement.nextSibling);
  return true;
}
function patch(el,html,key=""){
  if(!el||el._html===html&&el._key===key)return false;
  const keep=el._key===key;
  const details=new Map();
  const offsets=new Map();
  if(keep&&el.classList.contains("entry"))el.querySelectorAll(".message").forEach(msg=>{
    const id=msg.parentElement.previousElementSibling?.id;
    msg.querySelectorAll(".rich-block pre,.table-scroll").forEach((block,j)=>{
      if(block.scrollLeft)offsets.set(id+"-"+j,block.scrollLeft);
    });
  });
  if(keep)el.querySelectorAll("details[data-keep]").forEach(d=>details.set(d.dataset.keep,d.open));
  const y=keep?el.scrollTop:0, x=keep?el.scrollLeft:0;
  if(el.id!=="overlay"||!keep||!patchSheetInput(el,html))el.innerHTML=html;
  el._html=html;el._key=key;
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
// Keep older messages (including decoded images and scrolled code blocks)
// mounted while the desktop streams a reply or updates quota.
function patchChat(feed,rows){
  const before=new Map([...feed.children].map(el=>[el._key,el]));
  let cursor=feed.firstElementChild,changed=false;
  for(const [key,part] of rows){
    let node=before.get(key);
    if(!node){
      node=document.createElement("div");
      node.className="entry";
      feed.insertBefore(node,cursor);
    }else if(node!==cursor)feed.insertBefore(node,cursor);
    before.delete(key);
    if(patch(node,part,key))changed=true;
    cursor=node.nextElementSibling;
  }
  for(const node of before.values())node.remove();
  return changed;
}
function scrollState(){
  const feed=$("term-body");
  if(feed&&$("latest"))$("latest").style.display=feed.scrollHeight-feed.clientHeight-feed.scrollTop>65?"flex":"none";
}
function fitInput(){
  const inp=$("prompt-input");
  if(!inp||inp._value===inp.value&&inp._width===inp.clientWidth)return;
  const feed=$("term-body"),follow=feed.scrollHeight-feed.scrollTop-feed.clientHeight<65;
  inp._value=inp.value;inp._width=inp.clientWidth;
  inp.style.height="auto";inp.style.height=inp.scrollHeight+"px";
  if(follow)feed.scrollTop=feed.scrollHeight;
  scrollState();
}
const folder=()=>`<svg class="folder" viewBox="0 0 26 23" fill="none" aria-hidden="true"><path d="M1 5Q1 2 4 2H9L12 5H22Q25 5 25 8V17Q25 20 22 20H4Q1 20 1 17Z" fill="currentColor" opacity=".59"/><rect x="1" y="7" width="24" height="13.5" rx="2.7" fill="currentColor"/><path d="M2 8H24" stroke="#fff" opacity=".25"/></svg>`;
const i=k=>`<i aria-hidden="true">${icons[k]||""}</i>`;
const B=(act,html,cls="",id="",label="",off=false)=>`<button type="button" class="${cls}" data-act="${act}" data-id="${esc(id)}"${label?' aria-label="'+esc(label)+'"':""}${disabled(off)}>${html}</button>`;
const icon=(act,k,label,cls="",id="")=>B(act,i(k),"ic "+cls,id,label);
const row=(html,cls="")=>`<div class="row ${cls}">${html}</div>`, g=t=>`<div class="g">${t}</div>`, gap=g("");
const clip=t=>`<span class="clip">${esc(t)}</span>`, sub=t=>`<small class="clip">${esc(t)}</small>`;
const lbl=t=>`<div class="label">${esc(t)}</div>`, box=t=>`<div class="box">${t}</div>`;
const btn=(a,t,c="",id="",off=false)=>B(a,t,"btn "+c,id,"",off);
const item=(a,k,t,id="",desc="",right=i("CARET_RIGHT"),off=false)=>B(a,(k?i(k):"")+g(esc(t)+(desc?sub(desc):""))+right,"item",id,"",off);
const seg=(act,opts,key)=>`<div class="seg">${opts.map(([id,t])=>B(act,t,on(id===key),id)).join("")}</div>`;
const folded=new Set(), filesFor=new Map();
const modelProviders=Object.keys(providers).filter(k=>k!=="shell");
const types=Object.keys(providers).slice(0,3);
const providerTabs=(act,selected,shell=false)=>seg(act,(shell?types.concat("shell"):types).map(k=>[k,agentTile(k,20)+(k==="antigravity"?"Agy":k==="claude"?"Claude":providers[k])]),selected);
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
  return searchBox("Find account")+row(g("Account")+clip("Quota used"),"usage-heading")+options.filter(a=>matches([a.id,a.name,a.account_hint].join(" "))).map(a=>{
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
  return searchBox("Find account")+providerTabs("provider",provider)+
    (state.profiles.filter(a=>normalizeAgent(a.provider)===provider&&matches([a.id,a.name,a.account_hint].join(" "))).map(a=>{
      const [s,label]=ACCOUNT_MAP[a.state]||["idle",a.state];
      const panes=state.panes.filter(p=>p.profile===a.id);
      return '<section class="quota">'+row(agentTile(provider)+g('<b class="clip">'+esc(a.name)+'</b>')+sub(a.plan_type)+`<span class="stat ${stInfo(s)[1]}">${esc(label)}</span>`)+
        sub([a.account_hint,a.tokens_in+a.tokens_out?fmtTokens(a.tokens_in+a.tokens_out)+" tok":""].filter(Boolean).join(" · "))+
        (meter(a.window_5h)+meter(a.window_weekly)||sub(a.quota_pct!=null?usedPercent(100-a.quota_pct)+"% used":"Usage unavailable"))+
        panes.map(p=>B("focus",clip(p.project_name+" / "+paneName(p))+i("ARROW_UP_RIGHT"),"chip blue",p.id)).join("")+'</section>';
    }).join("")||empty("user","No matching accounts","Add accounts in desktop settings."));
}

// One write in flight per pane. Keep edits typed during a round trip and
// reconcile echoed snapshots only after the desktop replies with its revision.
function draftFor(id){
  if(!drafts.has(id))drafts.set(id,{thread:byId(id)?.chat?.thread,version:0,text:"",base:"",dirty:false});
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
    if(!pane||pane.chat?.thread!==d.thread){
      clearTimeout(d.timer);drafts.delete(id);filesFor.delete(id);
      if(pane&&(d.dirty||d.submitting))showToast("Session changed. Check your draft on desktop.");
      continue;
    }
    merge(d,pane.chat?.draft);
    if(d.offline&&d.dirty&&!d.conflict&&!d.flight)schedule(id,d);
  }
  if(modal?.thread&&byId(modal.pane)?.chat?.thread!==modal.thread)modal=null;
}
function schedule(id,d){
  clearTimeout(d.timer);
  d.timer=setTimeout(()=>writeDraft(id).catch(fail),100);
}
async function writeDraft(id,op="edit",turn){
  const d=draftFor(id);
  clearTimeout(d.timer);
  if(d.flight){
    if(op!=="edit"){
      const before=d.text;
      await d.flight;
      if(d.text===before&&drafts.get(id)===d)return writeDraft(id,op,turn);
      showToast("Draft changed. Review before sending.");
    }
    return;
  }
  if(!state||!byId(id)?.chat?.draft||d.conflict||d.composing||!d.version)return;
  if(!connected){d.retry=d.offline=true;return;}
  const text=d.text, files=[...(filesFor.get(id)||[])];
  if(op==="edit"?!d.dirty:(!text.trim()&&!files.length))return;
  const version=d.version;
  d.offline=false;
  d.sending=op!=="edit";
  if(d.sending&&$("prompt-input")?.dataset.pane===String(id))$("prompt-input").readOnly=true;
  // Defer validation until flight is assigned, even when validation throws.
  d.flight=Promise.resolve().then(async()=>{
    try{
      const valid=()=>connected&&state&&drafts.get(id)===d&&byId(id)?.chat?.thread===d.thread;
      const ids=d.sending?await uploadFiles(id,files,valid,n=>{
        d.progress=n;
        if(valid()&&selectedPaneId===id&&$("prompt-input"))updateComposer(byId(id));
      }):[];
      if(!valid())throw Error("Connection or session changed. Check the draft.");
      const body={pane:id,version,text,operation:op,files:ids,turn};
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
          const remaining=(filesFor.get(id)||[]).filter(f=>!files.includes(f));
          if(remaining.length)filesFor.set(id,remaining);else filesFor.delete(id);
          if(currentPane()?.id===id&&$("term-body"))$("term-body").scrollTop=$("term-body").scrollHeight;
        }
      }else throw Error("No draft confirmation from desktop.");
    }catch(error){
      d.retry=true;
      d.offline=!connected||error instanceof TypeError;
      if(d.sending&&d.offline)throw Error("Send unconfirmed. Check the chat before retrying.");
      throw error;
    }finally{
      d.flight=null;d.sending=false;d.progress=null;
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
  const p=byId(id);
  if(p?.chat){
    if(!d.composing&&!d.submitting){schedule(id,d);suggest(el);}
    updateComposer(p);
  }
  fitInput();
}
async function send(op="send"){
  const el=$("prompt-input");
  if(!el)return;
  if(!connected){showToast("Waiting for desktop. Send when reconnected.");return;}
  const id=Number(el.dataset.pane), p=byId(id), d=draftFor(id);
  if(!p||p.read_only||d.submitting)return;
  if(d.composing){
    el.blur();
    d.composing=false;edited(el);
    if(d.next){merge(d,d.next);d.next=null;}
  }
  const files=filesFor.get(id)||[];
  if(p.chat&&(!canSubmit(p,d,files)||(op==="steer"&&!canSteer(p.chat,files)))){render();return;}
  d.submitting=true;
  try{
    if(p.chat){updateComposer(p);await writeDraft(id,op,op==="steer"?p.chat.steer_turn:undefined);return;}
    const text=el.value;
    await input(id,"",text,true);
    if(el.value===text){d.text=el.value="";fitInput();}
  }finally{d.submitting=false;if(state&&tab==="live"&&selectedPaneId===id)render();}
}

function compose(p){
  if(p.read_only)return row(i("LOCK_SIMPLE")+g("Read-only agent")+(byId(p.parent_pane)?B("focus","Open parent"+i("ARROW_UP_RIGHT"),"chip blue",p.parent_pane):""),"box");
  if(p.prompt)return questionCard(p.prompt,!!p.chat);
  if(p.chat&&!p.chat.draft)return box("Draft unavailable. Check the desktop composer.");
  return (p.chat?"":'<div id="quick" class="row"></div>')+
    '<div class="composer'+(p.chat?"":" shell")+'"><div id="shelf"></div><textarea dir="auto" rows="1" id="prompt-input" data-pane="'+p.id+
    '" aria-label="Message" placeholder="Enter a command…"></textarea><div id="suggest"></div><div class="row control" id="control"></div></div>'+
    (p.chat?'<div id="engine" class="row profile"></div>':"");
}
function canSteer(c,files){
  return c.steer&&(!files.length||(c.steer_files&&(c.steer_images!==false||!files.some(f=>imageName(f.name)))));
}
function canSubmit(p,d,files){
  return connected&&!p.read_only&&!p.prompt&&p.chat.draft&&!p.chat.draft.local_files&&d.version&&!d.conflict&&
    !d.sending&&!d.submitting&&!d.switching&&(d.text.trim()||files.length);
}
function levels(c){return c.models.find(x=>x.id===c.model)?.efforts??c.efforts??[];}
function effortLabel(t){
  const k=t.toLowerCase().replace(/[-_]/g,"");
  return ({minimal:"Low",balanced:"Medium",default:"Medium",med:"Medium",xhigh:"Extra High",extrahigh:"Extra High"})[k]||t.charAt(0).toUpperCase()+t.slice(1);
}
function bars(opts,level){
  const count=Math.min(10,Math.max(4,opts.length));
  const lit=opts.length===1?count:1+Math.round(Math.max(0,opts.indexOf(level))*(count-1)/(opts.length-1));
  return '<span class="bars" aria-hidden="true">'+Array.from({length:count},(_,i)=>
    '<span class="'+(i<lit?"lit":"")+'" style="height:'+(4+10*i/(count-1))+'px"></span>').join("")+'</span>';
}
function effortSheet(c){
  const opts=levels(c);
  return opts.map(t=>B("effort",bars(opts,t)+g(esc(effortLabel(t)))+tick(c.effort===t),"item"+on(c.effort===t),t,"",!c.ready)).join("");
}
function contextPercent(ctx){return ctx.window?Math.min(100,Math.round(ctx.used*100/ctx.window)):null;}
function contextSheet(c,d){
  const ctx=c.context,pct=contextPercent(ctx);
  const count=n=>n==null?"—":Number(n).toLocaleString();
  const rows=[["Current context",count(ctx.used)+" / "+count(ctx.window)],["Session tokens",count(ctx.total)],
    ["Input",count(ctx.input)],["Output",count(ctx.output)],["Cached",count(ctx.cached)],["Cost",ctx.cost],["Protocol",ctx.protocol]];
  return (pct==null?"":row(g('<div class="rail"><div class="blue" style="width:'+pct+'%"></div></div>')+pct+"%"))+
    rows.filter(([,v])=>v!=null).map(([label,v])=>row(g(label)+esc(v),"detail")).join("")+
    btn("compact","Compact context","","",!c.ready||!d||!!d.text||d.submitting||!!d.conflict||!!c.draft?.local_files||filesFor.has(modal.pane));
}
function updateComposer(p){
  const el=$("prompt-input");
  if(!el)return;
  const d=draftFor(p.id), c=p.chat, files=filesFor.get(p.id)||[];
  merge(d,c?.draft);
  el.readOnly=!!(d.submitting||d.switching);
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
  const pct=contextPercent(c.context),plan=c.mode==="plan",running=busy(p),queue=running||c.queued>0;
  const locked=!c.ready||!connected||el.readOnly, blocked=!canSubmit(p,d,files);
  const opts=levels(c),effort=c.effort||opts[0];
  const model=c.model_label||c.model||agentName(p);
  el.placeholder=c.queue_paused&&c.queued?"Add to the paused queue…":queue?"Add a follow-up…":"Ask anything, @ files, / commands";
  patch($("shelf"),(d.conflict?B("conflict","Draft changed on desktop · Review","chip amber"):d.retry?B("sync","Not synced · Retry","chip amber"):"")+
    (c.draft.local_files?sub("Send or remove "+c.draft.local_files+" attachment(s) on desktop first."):"")+
    (files.length?'<div class="attachments">'+localFiles(files)+'</div>':"")+
    (d.progress!=null?sub("Uploading · "+d.progress+"%"):""));
  const select=B("engine",agentTile(paneAgentKey(p))+clip(model)+i("CARET_DOWN"),"model","","Model · "+model,el.readOnly)+
    (opts.length?B("efforts",bars(opts,effort)+clip(effortLabel(effort).replace("Extra High","XHigh"))+i("CARET_DOWN"),
      "effort","","Reasoning effort · "+effortLabel(effort),locked):"");
  const actions=(running?B("interrupt",'<span></span>',"ic halt","","Stop turn",!connected):"")+
    (canSteer(c,files)?B("steer",i("ARROWS_SPLIT")+"<span>Steer</span>","steer blue","","Steer current turn",blocked):"")+
    B("send-prompt",d.submitting?'<span class="spin"></span>':queue?i("QUEUE")+"<span>Queue</span>":i("ARROW_UP"),
      "act "+(queue?"enqueue":"ic"),"",queue?"Queue follow-up":"Send prompt",blocked);
  patch($("control"),B("attach",i("PLUS"),"ic","","Attach or mention",el.readOnly)+select+gap+actions);
  patch($("engine"),B("mode",i(plan?"MAP_TRIFOLD":"PAPER_PLANE_TILT")+(plan?"Plan":"Agent")+i("CARET_DOWN"),"chip","","Mode",locked||!c.modes.some(m=>m.id==="plan"))+
    (plan?'<span class="chip soft">'+i("LOCK_SIMPLE")+"Read only</span>":
      B("permission",i(c.bypass?"SHIELD_WARNING":"SHIELD_CHECK")+(c.bypass?"Bypass":c.mode==="untrusted"?"Strict":"Ask first")+i("CARET_DOWN"),
        "chip"+(c.bypass?" amber":""),"","Permissions",locked))+
    gap+B("budget",'<span class="ring" style="--pct:'+(pct||0)+'%"></span>'+clip(pct==null?(c.context.used?fmtTokens(c.context.used)+" context":""):pct+"% context"),
      "budget","","Context usage"));
}
const tick=yes=>yes?i("CHECK"):"";
const searchBox=hint=>`<label class="field">${i("MAGNIFYING_GLASS")}<input id="search" aria-label="${esc(hint)}" autocomplete="off" placeholder="${hint}" value="${esc(modal.query)}"></label>`;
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
      Object.entries(providers).filter(([k])=>types.includes(k)||k==="shell").map(([k,name])=>B("choose",agentTile(k)+g(name)+tick(k===modal.agent),"item",k)).join("")+
      (accounts.length?lbl("Account")+`<select id="account"><option value="">Desktop default</option>${accounts.map(a=>`<option value="${esc(a.id)}" ${a.id===modal.account?"selected":""}>${esc([a.name,usageSummary(a)].filter(Boolean).join(" · "))}</option>`).join("")}</select>`:"")+
      (pr.branch&&!pr.root&&modal.agent!=="shell"?item("worktree","GIT_BRANCH","New worktree","","",i("CARET_RIGHT")):"")+
      row(btn("spawn",modal.agent==="shell"?"Open terminal":"Start "+providers[modal.agent]+" chat","act"),"actions"));
}
function choices(p,agent){
  return state.profiles.filter(a=>normalizeAgent(a.provider)===agent&&(a.id===p.profile||accountReady(a)));
}
function login(p,k){
  const current=k===paneAgentKey(p),cli=k==="opencode"||k==="copilot";
  const options=choices(p,k);
  const account=modal.selected[k]??(current?p.profile:options[0]?.id)??null;
  const active=current&&account===(p.profile??null);
  return {account,active,cli,models:active?p.chat.models:profile(account)?.models||[],available:active||cli||options.some(a=>a.id===account)};
}
function engineSheet(p){
  const m=modal,k=m.agent,slots=login(p,k);
  const locked=!connected||busy(p)||!p.chat.ready&&!p.rate_limit;
  const hint=!connected?"Reconnecting…":locked?"Switch models when this turn finishes.":"";
  const rail=modelProviders.map(id=>B("engine-type",agentTile(id)+clip(id==="copilot"?"Copilot":providers[id]),on(k===id),id)).join("");
  const selected=slots.cli?sub("CLI login"):B("profiles",g(clip(profile(slots.account)?.name||"Default")+sub(usageSummary(profile(slots.account))))+
    i("CARET_DOWN"),"account","","Choose account",!choices(p,k).length);
  const list=(m.query?modelProviders:[k]).map(id=>{
    const {active,available,models,account,cli}=login(p,id);
    const label=providers[id];
    if(!available)return "";
    if(!models.length&&!active&&matches(label+" "+id))return B("select-model",g(esc(m.query?label:cli?"Use CLI login":"Use "+account))+
      i("CARET_RIGHT"),"item",JSON.stringify([id,account,null]),"",locked);
    return models.filter(x=>m.query.toLowerCase().trim().split(/\s+/).every(word=>matches([label,id,x.label,x.id,x.tag].join(" "),word))).map(x=>{
      const check=active&&x.id===p.chat.model;
      const detail=m.query?sub([label,profile(account)?.name].filter(Boolean).join(" · ")):"";
      return B("select-model",(m.query?agentTile(id):"")+g(esc(x.label||x.id)+detail)+
        tick(check),"item"+on(check),JSON.stringify([id,account,x.id]),"",locked||active&&!p.chat.ready);
    }).join("");
  }).join("");
  return searchBox("Search model or provider")+(hint?'<small class="picker-hint">'+hint+'</small>':"")+'<div class="picker"><div class="rail-left">'+
    '<div class="provider-list">'+lbl("Provider")+rail+'</div>'+
    '<div class="login">'+lbl("Account")+selected+'</div></div><div id="modelset">'+lbl("Model")+
    (list||sub(m.query?"No matching models":slots.available?"Waiting for desktop catalog":"Sign in on desktop."))+'</div></div>';
}
async function applyModel(p,m){
  const c=p.chat,d=drafts.get(p.id),{agent,account,model}=m;
  const valid=()=>state&&connected&&byId(p.id)?.chat?.thread===m.thread&&drafts.get(p.id)===d&&modal===m;
  if(!valid()||!d||d.switching||d.submitting||p.read_only||p.prompt||busy(p)){
    showToast(busy(p)?"Wait for the current turn to finish.":"The session changed. Reopen the picker.");
    return;
  }
  if(agent===paneAgentKey(p)&&account===(p.profile??null)){
    if(!c.ready)return showToast("Wait for the desktop session to be ready.");
    const option=c.models.find(x=>x.id===model);
    if(option&&model!==c.model)await input(p.id,"configure",JSON.stringify([c.driver,account,model,option.efforts?.includes(c.effort)?c.effort:null]));
  }else{
    if(!c.provider_picker||(!c.ready&&!p.rate_limit))return showToast("The session is not ready to switch.");
    if(filesFor.has(p.id))return showToast("Send or remove phone attachments before switching.");
    d.switching=true;render();
    try{
      if(d.flight)await d.flight;
      if(valid()&&d.dirty&&!d.conflict)await writeDraft(p.id);
      if(!valid())return;
      if(!byId(p.id).chat.draft||d.conflict||d.dirty||d.flight)return showToast("Sync the draft before switching.");
      await post("/api/chat/providers",{pane:p.id,thread:m.thread,select:{provider:agent,profile:account,model,version:d.version}});
    }finally{d.switching=false;render();}
  }
  if(modal===m)modal=null;
}
function sessionMenu(p){
  const chat=p.chat;
  return (chat&&p.supports_profiles&&!p.read_only?item("open-accounts","USER_CIRCLE",accountName(p),"",usageSummary(profile(p.profile))):"")+
    item("fullscreen",full?"CORNERS_IN":"CORNERS_OUT",full?"Exit focus":"Focus view")+
    (chat?.repository?item("repo","GIT_BRANCH","Repository","","Changes, history and CI/CD"):"")+
    (chat?item("export","FILE_ARROW_DOWN","Export visible chat", "","Markdown")+
      (chat.branch_source?item("branch","GIT_FORK","New branch session","","",i("CARET_RIGHT"),!chat.has_turns||busy(p)):""):
      item("history","CLOCK_COUNTER_CLOCKWISE","Scrollback")+item("copy","COPY","Copy output")+item("toggle-wrap","TEXT_ALIGN_LEFT",prefs.wrap?"Disable wrap":"Wrap lines"))+
    (!p.read_only?item("close","X","Close session"):"");
}
function sheet(){
  if(!modal)return "";
  const m=modal, p=m.pane?byId(m.pane):currentPane(), c=p?.chat, d=drafts.get(m.pane);
  const panel=(title,html,end="")=>'<section role="dialog" aria-modal="true" aria-label="'+esc(title)+'" class="sheet sheet-'+m.type+'">'+
    row(icon("close-settings",m.back||m.edit?"CARET_LEFT":"X","Close")+g("<h2>"+clip(title)+"</h2>")+end,"sheet-title")+
    '<div class="scroll">'+html+'</div></section>';
  if(m.pane&&!p)return panel("Session closed",sub("Return to Projects."));
  switch(m.type){
    case "agent-detail":return taskDetail(p,m);
    case "spawn":return panel("Session",spawnSheet());
    case "settings":return panel("Desktop",row(i("DESKTOP")+g(clip(hostTitle()))+sub(connected?"Connected":"Offline"),"item")+btn("disconnect","Disconnect device","danger"));
    case "accounts":return panel("Accounts",accounts());
    case "activity":return panel(statusLabels[m.filter],state.panes.filter(x=>sessionStatus(x)===m.filter).map(hit).join("")||sub("No remaining sessions"));
    case "sessions":return panel("Sessions",searchBox("Projects and sessions")+state.panes.filter(x=>matches(x.project_name+" "+paneName(x))).map(hit).join(""));
    case "agents":return panel("Agents",agentsPanel(m,c));
    case "repo":return panel(p.project_name,repoPanel(m),icon("repo-refresh","ARROW_CLOCKWISE","Refresh"));
    case "efforts":return panel("Reasoning effort",effortSheet(c));
    case "search":return panel("Search",searchBox("Projects and sessions")+state.projects.filter(t=>matches(t.name)).map(t=>row(folder()+g(clip(t.name))+pencil(t))).join("")+state.panes.filter(x=>matches([x.project_name,paneName(x),x.branch].join(" "))).map(hit).join(""));
    case "events":return panel("Recent activity",(state.alerts||[]).slice().reverse().map(a=>box(sub(a.time+" · "+a.profile)+esc(a.message))).join("")||sub("No recent activity"));
    case "disconnect":return panel("Disconnect?",'<p>Pair again to regain access.</p>'+btn("unpair","Disconnect","danger"));
    case "close":return panel("Close session?",'<p>'+esc(paneName(p))+' will close on desktop too.</p>'+btn("confirm-close","Close session","danger"));
    case "more":return panel("Session actions",sessionMenu(p));
    case "engine":return panel("Model & account",engineSheet(p));
    case "profiles":return panel("Choose account",accountPicker(p,m));
    case "confirm":return panel("Switch to "+providers[m.agent]+"?",'<p>Continue this chat with '+esc([profile(m.account)?.name||providers[m.agent],m.model].filter(Boolean).join(" · "))+'?</p>'+btn("commit-config","Switch","act","",d?.switching));
    case "mode":return panel("Mode",c.modes.filter(x=>!x.bypass&&x.id!=="untrusted").map(x=>item("set-mode",x.id==="plan"?"MAP_TRIFOLD":"LIGHTNING",x.id==="plan"?"Plan":"Agent",x.id,"",tick(x.id===c.mode))).join(""));
    case "permission":return panel("Permissions",c.modes.filter(x=>x.id!=="plan").map(x=>item(x.bypass?"bypass":"set-mode",x.bypass?"SHIELD_WARNING":"SHIELD_CHECK",x.bypass?"Bypass":x.id==="untrusted"?"Strict":"Ask first",x.id,"",tick(x.id===c.mode))).join(""));
    case "bypass":return panel("Enable bypass?",'<p>Tools can edit files and run commands on your computer without asking. Only use this in trusted projects.</p>'+btn("allow-bypass","Enable bypass","danger"));
    case "queue":return queueSheet(m,c,panel);
    case "budget":return panel("Context usage",contextSheet(c,d));
    case "attach":return panel("Add context",item("pick-files","PAPERCLIP","Attach files","","Up to 8 files · 12 MB total")+item("insert","AT","Mention project file","@")+item("insert","COMMAND","Commands","/"));
    case "preview":return panel(m.name||"File preview",previewBody(m));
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
    lastSheet?.controller?.abort();
    if(lastSheet?.url)URL.revokeObjectURL(lastSheet.url);
    lastSheet=null;
    rendered="";
    reading=null;clearImages();releaseFiles();
    root.innerHTML=!token?pairingScreen():empty("notch",reconnecting?"Reconnecting…":"Connecting…")+btn("unpair","Use a different pairing code");
    return;
  }
  const p=currentPane(), live=tab==="live"&&p, key=live?"pane-"+p.id+"-"+p.chat?.thread:tab, fresh=rendered!==key;
  if(fresh){
    reading=null;clearImages();
    rendered=key;
    root.innerHTML='<div id="screen"><div id="header"></div>'+(live?
      '<div class="transcript"><main id="term-body"></main><button class="ic" data-act="latest" id="latest" aria-label="Latest">'+i("ARROW_DOWN")+'</button></div><footer id="dock"></footer>':
      '<main id="list"></main>')+'<nav class="bnav"></nav></div><div id="overlay"></div>';
    if(live)$("term-body").onscroll=event=>{
      scrollState();
      const feed=event.currentTarget;
      if(feed.scrollTop<96&&feed.scrollHeight>feed.clientHeight+96&&!reading?.failed)earlier();
    };
  }
  $("screen").classList.toggle("focus",full);
  patch(root.querySelector(".bnav"),nav());
  if(live){
    mergeTail(p);
    patch($("header"),chatHead(p));
    const feed=$("term-body"), follow=fresh||feed.scrollHeight-feed.scrollTop-feed.clientHeight<65;
    feed.className=p.chat?"chat":"terminal"+(prefs.wrap?" wrap":"");
    const notice=(p.rate_limit?box(esc(p.rate_limit.reason)+(!p.read_only?B("dismiss_limit","Dismiss limit","chip blue",p.id):"")):"");
    if(p.chat){
      if(patchChat(feed,chatRows(p,notice)))observeImages(feed,p);
    }else patch(feed,notice+renderTerminalHtml(p.output,prefs.wrap));
    patch($("dock"),compose(p),p.prompt?.id||key);
    updateComposer(p);
    if(follow)feed.scrollTop=feed.scrollHeight;
    scrollState();
    // Tool-only pages can collapse to a single line with no room to scroll.
    if(reading?.older&&!reading.failed&&feed.scrollHeight<=feed.clientHeight)earlier();
  }else{
    patch($("header"),topBar());
    $("list").className=tab==="projects"?"":"pad";
    patch($("list"),tab==="projects"?projects():settingsPage());
  }
  renderSheet(p);
}
function renderSheet(p){
  const overlay=$("overlay");
  if(lastSheet&&lastSheet!==modal){
    lastSheet.scroll=overlay.querySelector(".scroll")?.scrollTop||0;
    lastSheet.controller?.abort();
    if(lastSheet.url)URL.revokeObjectURL(lastSheet.url);
  }
  releaseFiles();
  const sy=overlay.querySelector(".scroll")?.scrollTop||0;
  $("screen").inert=!!modal;
  const modalKey=modal?[modal.type,modal.key,modal.edit?.row.key,modal.start,modal.agent,modal.view].join("/"):null;
  const same=overlay._key===modalKey&&modal===lastSheet;
  if(patch(overlay,sheet(),modalKey)){
    observeImages(overlay,p);
    const scroll=overlay.querySelector(".scroll");
    if(scroll)scroll.scrollTop=same?sy:modal?.scroll||0;
    if(!same&&modal?.edit&&$("edit-text"))$("edit-text").value=modal.edit.text;
    if(!same&&["find","search"].includes(modal?.type))$("search")?.focus();
  }
  lastSheet=modal;
}
function updateUI(){render();}
function activate(id){
  if(!byId(id))return;
  if(tab!=="live")previous=tab;
  tab="live";selectedPaneId=Number(id);modal=opening=null;full=false;
  if(sessionStatus(byId(id))==="unread"&&connected)input(selectedPaneId,"seen").catch(fail);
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
function closePanel(){
  if(modal?.edit){
    if(modal.busy)return;
    modal.edit=null;modal.error="";
  }else modal=modal?.back||null;
}
async function action(button){
  const {act,id}=button.dataset;
  const p=modal?.pane?byId(modal.pane):currentPane();
  const pane=p?.id;
  if(modal?.type==="queue"&&modal.busy&&act!=="close-settings")return;
  if(act==="tab"){
    if(button.dataset.tab==="live"){
      if(p)activate(p.id);else showToast("Open a session in Projects first.");
    }else {tab=button.dataset.tab;modal=opening=null;full=false;}
  }
  else if(act==="focus")activate(id);
  else if(act==="open-link"){
    await input(pane,"open_link",button.dataset.url);
    showToast("Sent to TernaryCode Browser");
  }
  else if(act==="agent-detail"&&p?.chat?.agents?.some(a=>a.key===id)){
    const back=modal?.type==="agents"?modal:modal?.back;
    const positions=modal?.positions||new Map();
    if(modal?.type==="agent-detail")positions.set(modal.key,$("overlay").querySelector(".scroll").scrollTop);
    modal={type:act,pane,thread:p.chat.thread,key:id,back,pages:back?.pages,positions,scroll:positions.get(id)};
  }
  else if(act==="exit-agents")modal=null;
  else if(act==="open-settings")modal={type:"settings"};
  else if(act==="close-settings")closePanel();
  else if(act==="activity")modal={type:act,filter:id};
  else if(act==="repo"){
    modal={type:act,pane,thread:p.chat.thread,serial:0};
    await loadRepo(modal,"changes");
  }
  else if(act==="repo-view"||act==="repo-job"||act==="repo-refresh")await loadRepo(modal,act==="repo-job"?{jobs:Number(id)}:act==="repo-view"?id:modal.view);
  else if(act==="plan"){
    const el=$("plan");if(el){el.open=true;el.scrollIntoView({block:"center"});}
    return;
  }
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
      render();
      const el=$("overlay").querySelector(".scroll");if(el)el.scrollTop=el.scrollHeight;
    }
  }else if(act==="theme"){prefs.theme=id;savePrefs();}
  else if(act==="toggle-wrap"){prefs.wrap=!prefs.wrap;savePrefs();}
  else if(act==="larger"||act==="smaller"){
    prefs[id]=Math.min(22,Math.max(id==="chatSize"?12:9,prefs[id]+(act==="larger"?1:-1)));savePrefs();
  }else if(act==="unpair"){clearAuth(false);return;}
  else if(act==="fullscreen"){full=!full;modal=null;}
  else if(act==="key")await input(pane,"",keys[id],false);
  else if(act==="send-prompt"||act==="steer"){modal=null;render();await send(act==="steer"?"steer":"send");return;}
  else if(act==="earlier")return earlier();
  else if(act==="expand-reply"){
    const r=reading;
    const data=await post("/api/chat/history",{operation:"message",pane,thread:r.thread,message:Number(id)});
    const detail=data.items?.[0];
    if(reading?.pane!==pane||reading.thread!==r.thread||detail?.role!=="assistant"||String(detail.id)!==id)return;
    const index=reading.items.findIndex(m=>m.id===detail.id&&m.expandable&&detail.text.startsWith(m.text.slice(0,-1)));
    if(index===-1)return;
    reading.items[index]=detail;
    reading.expanded.set(detail.id,detail);
    const feed=$("term-body"),y=feed.scrollTop;
    render();feed.scrollTop=y;scrollState();return;
  }
  else if(act==="latest"){$("term-body").scrollTop=$("term-body").scrollHeight;return;}
  else if(act==="provider"){provider=id;modal.query="";}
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
  else if(["events","search","accounts","sessions","find","budget","attach","permission","queue","conflict","mode","efforts","agents"].includes(act)){
    modal={type:act,pane,query:"",thread:p?.chat?.thread,start:0,model:p?.chat?.model};
  }
  else if(act==="engine"||act==="open-accounts"){
    modal={type:"engine",pane,thread:p.chat.thread,query:"",agent:paneAgentKey(p),selected:{}};
    if(act==="open-accounts")modal={...modal,type:"profiles",account:p.profile,back:modal};
  }
  else if(act==="engine-type"){modal.agent=id;modal.query="";}
  else if(act==="profiles")modal={...modal,type:"profiles",account:login(p,modal.agent).account,query:"",back:modal};
  else if(act==="account"){
    modal.selected[modal.agent]=id;
    modal=modal.back;
    modal.query="";
  }
  else if(act==="select-model"){
    const [agent,account,model]=JSON.parse(id);
    Object.assign(modal,{account,model});
    if(agent===paneAgentKey(p)&&account===(p.profile??null))await applyModel(p,modal);
    else modal={...modal,type:"confirm",agent,back:modal};
  }
  else if(act==="commit-config")await applyModel(p,modal);
  else if(act==="effort"){
    const c=p.chat;
    if(c.ready&&c.model===modal.model&&levels(c).includes(id)){
      if(c.models.some(x=>x.id===c.model&&x.efforts?.includes(id)))
        await input(pane,"configure",JSON.stringify([c.driver,p.profile??null,c.model,id]));
      else await input(pane,"effort",id);
    }else showToast("The model changed. Check the current effort.");
    modal=null;
  }
  else if(act==="set-mode"){await input(pane,"mode",id);modal=null;}
  else if(act==="bypass")modal={type:"bypass",pane,id,driver:p.chat.driver,thread:p.chat.thread};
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
  else if(act==="compact"){
    modal=null;render();const el=$("prompt-input");
    if(el&&!el.value){el.value="/compact";edited(el);await send();}
  }
  else if(act==="resume-queue")await queueAction(modal,p,"resume",id);
  else if(act==="queue-add")pickFiles(p,modal.edit);
  else if(act==="remove-kept"&&!modal.busy)modal.edit.keep=modal.edit.keep.filter(j=>j!==Number(id));
  else if(act==="remove-added"&&!modal.busy)modal.edit.added.splice(Number(id),1);
  else if(act==="queue-local")await previewFile(p,null,false,modal.edit.added[+id]);
  else if(act.startsWith("queue-"))await queueAction(modal,p,act.slice(6),id);
  else if(act==="jump"){modal=null;render();$("msg-"+id)?.scrollIntoView({block:"center"});return;}
  else if(act==="export"){
    const md=reading.items.map(x=>"## "+x.role+"\n\n"+x.text).join("\n\n");
    saveBlob(new Blob([md],{type:"text/markdown"}),"chat-"+pane+".md");modal=null;
  }
  else if(act==="download"||act==="preview")await previewFile(p,id,act==="download");
  else if(act==="local-preview")await previewFile(p,null,false,filesFor.get(pane)[+id]);
  else if(act==="zoom"){button.classList.toggle("enlarged");return;}
  else if(act==="save")saveBlob(modal.blob,modal.name);
  else if(act==="share-file"){
    try{await navigator.share({files:[modal.share]});}
    catch(e){if(e.name!=="AbortError")showToast("Sharing unavailable. Use Download instead.");}
  }
  else if(act==="pick-files"){modal=null;pickFiles(p);}
  else if(act==="remove-file"){
    if(drafts.get(pane)?.submitting)return showToast("Wait for sending to finish.");
    const files=filesFor.get(pane);if(!files)return;
    files.splice(+id,1);if(!files.length)filesFor.delete(pane);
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
  if(e.target.id==="overlay"){closePanel();render();return;}
  const b=e.target.closest("button[data-act]");
  if(!b||b.disabled||b.dataset.pending)return;
  b.dataset.pending="true";
  action(b).catch(fail).finally(()=>delete b.dataset.pending);
});
root.addEventListener("input",e=>{
  const el=e.target;
  if(el.id==="prompt-input")edited(el);
  if(el.id==="search"&&!e.isComposing&&!el.composing){modal.query=el.value;renderSheet(currentPane());}
  if(el.id==="edit-text"&&modal?.edit)modal.edit.text=el.value;
});
root.addEventListener("compositionstart",e=>{
  if(e.target.id==="search")e.target.composing=true;
  if(e.target.id==="prompt-input")draftFor(+e.target.dataset.pane).composing=true;
});
root.addEventListener("paste",e=>{
  if(!e.clipboardData?.files.length||!["prompt-input","edit-text"].includes(e.target.id))return;
  const p=currentPane();
  if(p?.chat){e.preventDefault();addFiles(p,e.clipboardData.files,modal?.edit);}
});
root.addEventListener("compositionend",e=>{
  if(e.target.id==="search"&&modal){
    e.target.composing=false;modal.query=e.target.value;renderSheet(currentPane());
  }
  if(e.target.id==="prompt-input"){
    const el=e.target,d=draftFor(+el.dataset.pane);d.composing=false;edited(el);
    if(d.next){merge(d,d.next);d.next=null;render();}
  }
});
root.addEventListener("change",e=>{if(e.target.id==="account")modal.account=e.target.value;});
// Leave table/code scrolling and browser edge gestures alone.
let swipe;
root.addEventListener("touchstart",e=>{
  swipe=null;
  if(modal?.type!=="agent-detail"||e.touches.length!==1||e.target.closest("pre,.table-scroll,button"))return;
  const {clientX:x,clientY:y}=e.touches[0];
  if(x>24&&x<innerWidth-24)swipe={x,y,view:modal};
},{passive:true});
root.addEventListener("touchend",e=>{
  const start=swipe;swipe=null;
  if(!start||start.view!==modal||e.touches.length||!e.changedTouches.length)return;
  const dx=e.changedTouches[0].clientX-start.x,dy=e.changedTouches[0].clientY-start.y;
  if(Math.abs(dx)>60&&Math.abs(dx)>2*Math.abs(dy)){
    const label=dx<0?"Next task":"Previous task";
    $("overlay").querySelector('.task-bar [aria-label="'+label+'"]')?.click();
  }
},{passive:true});
root.addEventListener("touchcancel",()=>{swipe=null;},{passive:true});
document.addEventListener("keydown",e=>{
  if(e.isComposing||e.keyCode===229)return;
  if(e.key==="Escape"&&(modal||full)){if(modal)closePanel();else full=false;render();return;}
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
  const feed=$("term-body"),follow=feed&&feed.scrollHeight-feed.scrollTop-feed.clientHeight<65;
  document.body.classList.toggle("typing",window.innerHeight-v.height>110);
  document.body.style.height=v.height+"px";document.body.style.transform="translateY("+v.offsetTop+"px)";
  if(feed){fitInput();if(follow)feed.scrollTop=feed.scrollHeight;scrollState();}
}
window.visualViewport?.addEventListener("resize",viewport);
window.visualViewport?.addEventListener("scroll",viewport);
viewport();
if(urlPair)doPair(urlPair,draftName);
else{render();if(token)startLive();}
