"use strict";
const pages = {live:["chat","Live"], overview:["squares","Overview"], inbox:["tray","Inbox"], projects:["folder","Projects"], accounts:["user","Accounts"]};
const providers = {codex:"Codex", claude:"Claude Code", antigravity:"Antigravity", shell:"Shell"};
const keys = {"Esc":"\x1b","Ctrl C":"\x03","Tab":"\t","↑":"\x1b[A","↓":"\x1b[B","←":"\x1b[D","→":"\x1b[C","Enter":"\r"};
const drafts = new Map();
let modal=null, full=false, filter="all", provider="all", sending=false, opening=null;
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
const status = p => `<span class="status ${stInfo(effectivePaneStatus(p))[1]}"><i class="dot"></i>${esc(effectivePaneLabel(p))}</span>`;
const icon = (act,svg,label) => `<button class="icon" data-act="${act}" title="${esc(label)}" aria-label="${esc(label)}">${ic(svg)}</button>`;
const empty = (svg,title,desc="") => `<div class="empty">${ic(svg)}<h2>${esc(title)}</h2>${esc(desc)}</div>`;
const post = (path,payload={}) => api(path,{method:"POST",body:JSON.stringify(payload)});
const input = (pane,action,text="",enter=false) => post(`/api/pane/${pane}/input`,{action,text,enter});
const projectList = () => state.projects.flatMap(p=>[p,...(p.worktrees||[]).map(w=>({...w,name:p.name+" / "+w.name,root:p.id}))]);
function resetWorkspace(){
  modal=opening=selectedPaneId=null;
  drafts.clear();
  full=false;tab="live";projectQuery="";provider=filter=inboxFilter="all";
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
function segment(act,opts,active){
  return `<div class="segment">${opts.map(([id,text])=>`<button data-act="${act}" data-id="${esc(id)}" aria-pressed="${id===active}" class="${on(id===active)}">${esc(text)}</button>`).join("")}</div>`;
}
function chrome(){
  const p=currentPane(), n=state.panes.filter(attn).length;
  const navigation=Object.entries(pages).map(([id,[svg,label]])=>`<button data-act="tab" data-tab="${id}" class="${on(id===tab)}" aria-pressed="${id===tab}">${ic(svg)}${label}${id==="inbox"&&n?`<span class="badge">${n}</span>`:""}</button>`).join("");
  const title=tab==="live"&&p?`${ic("folder")}<h1 class="clip">${esc(p.project_name)}</h1>${p.branch?`<span class="desktop muted mono clip">${ic("fork","s14")} ${esc(p.branch)}</span>`:""}`:
    `<h1>${pages[tab][1]}</h1>`;
  const recent=state.panes.map(x=>`<button data-act="focus" data-id="${x.id}" class="${on(tab==="live"&&p===x)}">${agentTile(paneAgentKey(x))}
    <span class="grow clip">${esc(paneName(x))}<small class="clip">${esc(x.project_name)}</small></span><i class="dot ${stInfo(effectivePaneStatus(x))[1]}"></i></button>`).join("");
  return `<div class="app${full?" full":""}">
    <aside class="rail">
      <div class="brandbar brand">${APP_LOGO}TernaryCode</div><nav class="bnav">${navigation}</nav>
      <div class="recent"><div class="spread muted small">Sessions <span>${state.panes.length}</span></div>${recent}</div>
      <div class="railfoot spread"><span class="row clip"><i class="dot conn"></i>${esc(hostTitle())}</span>${icon("open-settings","gear","Settings")}</div>
    </aside>
    <main>
      <div class="top row"><span class="mobile"><i class="dot conn"></i></span><div class="where">${title}</div>
        <button class="primary" data-act="open-spawn" ${disabled(!state.projects.length)}>${ic("plus","s14")} New session</button>
        <span class="mobile">${icon("open-settings","gear","Settings")}</span></div>
      <div id="content" class="pane"></div>
    </main></div>`;
}

// Only formatting tokens become HTML. All provider and project text is escaped.
// Use buttons so a modifier click cannot send chat links to the phone's browser.
function webLink(label,url){
  return `<button type="button" class="web-link" data-act="open-link" data-url="${esc(url)}" title="Open in TernaryCode · ${esc(url)}">${esc(label)}</button>`;
}
function inline(s,links=true){
  return s.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*|\[[^\]\n]+\]\(https?:\/\/(?:[^()\s]|\([^()\s]*\))+\)|\bhttps?:\/\/[^\s<>"`]+)/gi).map((t,i)=>{
    if(i%2===0)return esc(t);
    if(t[0]==="`")return "<code>"+esc(t.slice(1,-1))+"</code>";
    if(t[0]==="*")return "<strong>"+inline(t.slice(2,-2),links)+"</strong>";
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
function markdown(s){
  const lines=String(s||"").split("\n"), out=[];
  const cells=l=>l.trim().replace(/^\||\|$/g,"").split("|").map(v=>inline(v.trim()));
  for(let i=0;i<lines.length;i++){
    const line=lines[i];
    if(/^\s*```/.test(line)){
      const code=[];
      while(++i<lines.length&&!/^\s*```/.test(lines[i]))code.push(lines[i]);
      out.push("<pre>"+esc(code.join("\n"))+"</pre>");
    }else if(line.includes("|")&&/^\s*\|?\s*:?-{3,}:?\s*\|/.test(lines[i+1]||"")){
      let html="<div style='overflow:auto'><table><tr><th>"+cells(line).join("</th><th>")+"</th></tr>";
      i++;
      while(lines[i+1]?.includes("|"))html+="<tr><td>"+cells(lines[++i]).join("</td><td>")+"</td></tr>";
      out.push(html+"</table></div>");
    }else if(/^#{1,6} /.test(line))out.push("<h3>"+inline(line.replace(/^#+ /,""))+"</h3>");
    else if(/^\s*[-*] /.test(line)){
      const items=[];
      do{items.push("<li>"+inline(lines[i].replace(/^\s*[-*] /,""))+"</li>");i++;}while(/^\s*[-*] /.test(lines[i]||""));
      i--;out.push("<ul>"+items.join("")+"</ul>");
    }else if(line.trim())out.push("<p>"+inline(line)+"</p>");
  }
  return `<div class="message">${out.join("")}</div>`;
}
function chatBody(p){
  const c=p.chat, items=c.items, parts=[];
  for(let i=0;i<items.length;i++){
    const m=items[i];
    if(m.role==="user"){
      parts.push(`<div class="user">${inline(m.text)}${m.files.map(f=>`<div class="small">${esc(f)}</div>`).join("")}</div>`);
    }else if(m.role==="assistant"){
      const stats=[m.model,m.ms?Math.round(m.ms/100)/10+"s":"",m.tokens?fmtTokens(m.tokens)+" tok":""].filter(Boolean).join(" · ");
      parts.push(`<article class="answer"><div class="byline">${agentTile(paneAgentKey(p))}${esc(agentName(p))}<span class="small clip">${esc(stats)}</span>
        <button class="icon copy" data-act="copy" data-id="${m.id}" aria-label="Copy response">${ic("copy")}</button></div>${markdown(m.text)}</article>`);
    }else if(m.role==="tool"){
      const tools=[m];
      while(items[i+1]?.role==="tool")tools.push(items[++i]);
      const last=tools.at(-1), errors=tools.filter(x=>x.state==="failed").length;
      parts.push(`<details class="steps" data-keep="tools-${m.id}"><summary>${ic("right","s14 arrow")}${errors?`<span class="warn">${errors} failed · </span>`:""}${tools.length} step${tools.length===1?"":"s"} · <span class="clip">${esc(last.text)}</span></summary>
        ${tools.map(t=>`<div class="tool"><span class="${stInfo(t.state)[1]}">${esc(t.text)}</span> <span class="mono">${esc(t.target)}</span></div>`).join("")}</details>`);
    }else parts.push(`<div class="note ${m.role==="error"?"error":""}">${esc(m.text)}</div>`);
  }
  if(c.plan.length||c.proposal){
    parts.push(`<details class="notice" data-keep="plan" open><summary>${ic("right","s14 arrow")}<b>Plan</b>${c.plan.length?`<span class="muted">${c.plan.filter(s=>s.status==="done").length} / ${c.plan.length}</span>`:""}</summary>
      ${markdown(c.proposal)}${c.plan.map(s=>`<div class="row">${ic(stInfo(s.status)[0],"s14 "+stInfo(s.status)[1])}${esc(s.label)}</div>`).join("")}
      ${c.can_implement&&!p.read_only?'<button class="btn" data-act="implement">Implement plan</button>':""}</details>`);
  }
  if(c.error&&items.at(-1)?.text!==c.error)parts.push(`<div class="note error">${esc(c.error)}</div>`);
  if(busy(p))parts.push(`<div class="row small">${ic("notch","s14 spin running")} Working…</div>`);
  if(!parts.length)parts.push(`<div class="empty">${agentTile(paneAgentKey(p))}<h2>${esc(agentName(p))}</h2>${esc(p.activity?.label||p.project_name)}</div>`);
  return parts.join("");
}

function picker(key,label,values,selected,fallback,enabled,logo=""){
  const options=values.map(v=>typeof v==="string"?{id:v,label:v}:v);
  const caption=options.find(v=>v.id===selected)?.label||fallback||label;
  const show=enabled&&options.length;
  return `<label class="pick" title="${esc(label)}">${logo}<span class="clip">${esc(caption)}</span>
    ${show?`${ic("down")}<select aria-label="${label}" data-action="${key}"><option value="" disabled ${!options.some(v=>v.id===selected)?"selected":""}>${esc(caption)}</option>
      ${options.map(v=>`<option value="${esc(v.id)}" ${v.id===selected?"selected":""}>${esc(v.label)}</option>`).join("")}</select>`:""}</label>`;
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
function controls(p){
  const c=p.chat;
  if(p.read_only)return `<div class="notice">${ic("lock")} Read-only child session${byId(p.parent_pane)?`<button class="btn" data-act="focus" data-id="${p.parent_pane}">Open parent</button>`:""}</div>`;
  if(p.prompt)return questionCard(p.prompt,!!c);
  const notices=[];
  if(p.rate_limit)notices.push(`<div class="notice"><b class="warn">Usage limit reached</b>${esc(p.rate_limit.reason)}<div class="spread"><small>${esc(fmtReset(p.rate_limit.resets_at_unix))}</small><button class="link" data-act="dismiss_limit">Dismiss</button>${canSwitch(p)?'<button class="btn" data-act="switch">Switch account</button>':""}</div></div>`);
  if(c?.error)notices.push(`<div class="spread"><span class="error small clip">${esc(c.error)}</span><button class="link" data-act="retry">Retry</button></div>`);
  if(c?.queued)notices.push(`<div class="small">${c.queued} queued</div>`);
  const shortcuts=showQuickKeys&&!c?`<div class="toolrow">${Object.keys(keys).map(k=>`<button class="btn" data-act="key" data-id="${k}">${k}</button>`).join("")}</div>`:"";
  const tools=c?`${picker("mode","Mode",c.modes,c.mode,c.mode_label,c.ready)}
    <span class="grow"></span>${picker("model","Model",c.models,c.model,c.model_label,c.ready,agentTile(paneAgentKey(p)))}
    ${c.efforts.length?picker("effort","Effort",c.efforts,c.effort,c.effort,c.ready):""}`:
    `${icon("keys","kb","Keyboard shortcuts")}${icon("toggle-wrap","wrap","Toggle line wrapping")}<span class="grow"></span>`;
  return `${notices.join("")}${shortcuts}<div class="composer${c?"":" shell"}">
    <textarea id="prompt-input" data-pane="${p.id}" rows="1" spellcheck="false" placeholder="${c?busy(p)?"Queue a follow-up…":"Message "+esc(agentName(p))+"…":"Enter a command…"}" aria-label="Message"></textarea>
    <div class="row">${tools}${busy(p)?icon("interrupt","stop","Stop"):""}
      <button class="primary" data-act="send-prompt" aria-label="${c&&busy(p)?"Queue message":"Send"}">${ic("up")}</button></div></div>`;
}
function live(){
  const p=currentPane();
  if(!p)return empty("chat","No open sessions","Choose New session or resume a chat from Projects.");
  const a=profile(p.profile);
  const quota=a?[a.window_5h,a.window_weekly].filter(w=>w?.used_pct!=null).map(w=>(/^weekly$/i.test(w.label)?"Wk":w.label)+" "+Math.round(w.used_pct)+"%").join(" · "):"";
  return `<div class="tabs">${state.panes.map(x=>`<button data-act="focus" data-id="${x.id}" class="${on(x===p)}" title="${esc(x.project_name)}">${agentTile(paneAgentKey(x))}
      <span class="clip">${esc(paneName(x))}</span>${busy(x)||attn(x)?`<i class="dot ${stInfo(effectivePaneStatus(x))[1]}"></i>`:""}</button>`).join("")}</div>
    <header class="sessionmeta row">
      ${p.supports_profiles?`<button class="link" data-act="switch" ${canSwitch(p)?"":"disabled"}>${agentTile(paneAgentKey(p))}<span class="clip">${esc(accountName(p))}</span>${canSwitch(p)?ic("down","s12"):""}</button>`:agentTile(paneAgentKey(p))}
      <span class="mono grow clip" title="${esc(quota)}">${esc(quota||p.branch||"")}</span>
      ${status(p)}${icon("fullscreen",full?"x":"expand",full?"Exit focus":"Focus view")}${icon("more","more","Session actions")}
    </header>
    <div class="stream"><div id="term-body" class="feed${p.chat?"":" terminal"+(prefs.wrap?" wrap":"")}">
    ${p.chat?`<div class="column">${chatBody(p)}</div>`:renderTerminalHtml(p.output,prefs.wrap)}</div>
    <button class="icon" data-act="latest" id="latest" aria-label="Latest">${ic("down")}</button></div>
    <div class="dock" id="dock">${controls(p)}</div>`;
}
function paneRow(p){
  return `<button class="rowbtn" data-act="focus" data-id="${p.id}">${agentTile(paneAgentKey(p))}
    <span class="grow clip">${esc(paneName(p))}<small class="clip">${esc([p.project_name,p.profile].filter(Boolean).join(" · "))}</small></span>${status(p)}</button>`;
}
function overview(){
  const groups={all:state.panes,active:state.panes.filter(p=>busy(p)||attn(p)),waiting:state.panes.filter(attn)};
  return `<header class="spread">${segment("filter",Object.entries(groups).map(([k,arr])=>[k,k[0].toUpperCase()+k.slice(1)+" "+arr.length]),filter)}</header>
  <div class="grid">${groups[filter].map(p=>{
    const items=p.chat?.items||[], u=items.findLastIndex(m=>m.role==="user");
    const reply=items.slice(u+1).findLast(m=>m.role==="assistant"||m.role==="error");
    const msg=p.prompt?.question||p.prompt?.title||p.chat?.error||reply?.text||items.at(-1)?.text||p.activity?.label||p.status_label;
    return `<section class="tile"><header class="row">${ic("folder")}<b class="clip grow">${esc(p.project_name)}</b>${status(p)}</header>
      <button data-act="focus" data-id="${p.id}">${p.chat&&u>=0?`<div class="user"><span>${esc(items[u].text)}</span></div>`:""}
      <div class="row">${agentTile(paneAgentKey(p))}<b class="clip">${esc(agentName(p))}</b><small class="clip">${esc([p.profile,p.chat?.model_label,p.chat?.effort].filter(Boolean).join(" · "))}</small></div>
      ${p.chat?`<div class="excerpt">${inline(msg||"",false)}</div>`:`<div class="terminal-mini">${renderTerminalHtml(p.output.trimEnd().split("\n").slice(-7).join("\n"),false)}</div>`}</button></section>`;
  }).join("")||empty("squares","No matching sessions")}</div>`;
}
function inbox(){
  const panes=state.panes.filter(attn);
  const needs=p=>!!p.prompt||isUrgentPane(p);
  const visible=panes.filter(p=>inboxFilter==="all"||needs(p)===(inboxFilter==="needs"));
  const opts=[["all","All "+panes.length],["needs","Needs input "+panes.filter(needs).length],["finished","Finished "+panes.filter(p=>!needs(p)).length]];
  return `<header>${segment("inbox-filter",opts,inboxFilter)}</header><div class="list">
    ${visible.map(p=>`<section>${paneRow(p)}<div class="spread" style="padding:0 6px 13px">
      <button class="grow clip" style="display:block;text-align:left" data-act="focus" data-id="${p.id}">${esc(p.prompt?.question||p.prompt?.title||p.message||p.rate_limit?.reason||p.chat?.items.at(-1)?.text||"Open session")}</button>
      ${p.prompt||p.read_only?"":`<button class="link" data-act="${p.rate_limit?"dismiss_limit":"seen"}" data-id="${p.id}">${p.rate_limit?"Dismiss limit":"Mark seen"}</button>`}</div></section>`).join("")||empty("tray","You're all caught up","Questions, approvals and results will appear here.")}</div>
    ${inboxFilter==="all"&&state.alerts?.length?`<h3 class="section">Recent activity</h3><div class="list">${state.alerts.slice(0,24).map(a=>`<div style="padding:12px 0;overflow-wrap:anywhere"><small>${esc([a.time,a.profile].filter(Boolean).join(" · "))}</small><p>${esc(a.message)}</p></div>`).join("")}</div>`:""}`;
}
function projectRows(){
  const query=projectQuery.trim().toLowerCase();
  const projects=state.projects.map(pr=>{
    const targets=[pr,...pr.worktrees||[]];
    const panes=state.panes.filter(p=>targets.some(t=>t.id===p.project_id));
    if(query&&![...targets.flatMap(t=>[t.name,t.branch]),...panes.map(paneName)].some(v=>v?.toLowerCase().includes(query)))return "";
    const rows=targets.map(t=>{
      const children=panes.filter(p=>p.project_id===t.id);
      return `<div class="sub">${t===pr?"":`<div class="spread">${ic("fork")}<span class="grow clip">${esc(t.name)}</span><button class="icon" data-act="open-spawn" data-id="${t.id}" aria-label="Open worktree">${ic("plus")}</button></div>`}
        ${children.map(paneRow).join("")}<button class="link" data-act="open-spawn" data-id="${t.id}">${ic("history","s14")} New or resume session</button></div>`;
    }).join("");
    return `<details class="project" data-keep="project-${pr.id}" ${panes.length||query?"open":""}><summary>${ic("right","arrow s14")}${ic("folder")}
      <span class="clip grow">${esc(pr.name)}</span><span class="mono muted clip">${esc(pr.branch)}</span><small>${panes.length||""}</small></summary>${rows}</details>`;
  });
  return projects.join("")||empty("search","No matching projects");
}
function projects(){
  return `<div class="search">${ic("search")}<input id="proj-search" type="search" placeholder="Search projects, worktrees and sessions" aria-label="Search projects" value="${esc(projectQuery)}"></div><div class="list" id="project-list">${projectRows()}</div>`;
}
function meter(w){
  if(!w)return "";
  const pct=w.used_pct==null?null:Math.round(w.used_pct);
  return `<div class="meter"><span>${esc(w.label)}</span><div class="track">${pct==null?"":`<i class="${pct>=90?"hot":""}" style="width:${Math.min(100,Math.max(0,pct))}%"></i>`}</div>
   <span>${pct==null?fmtTokens(w.tokens)+" tok":pct+"%"}</span><span>${esc(fmtReset(w.resets_at_unix)||"—")}</span></div>`;
}
function accounts(){
  const list=state.profiles;
  const types=[...new Set(list.map(a=>normalizeAgent(a.provider)))];
  if(!types.includes(provider))provider="all";
  const tabs=[["all","All"],...types.map(k=>[k,k==="antigravity"?"Agy":providers[k]||k])];
  return `<header class="spread">${segment("provider",tabs,provider)}<small>Failover · ${esc(state.failover_mode)}</small></header>
    ${types.filter(t=>provider==="all"||provider===t).map(t=>`<h3 class="section row">${agentTile(t)} ${esc(providers[t]||t)}<span class="grow"></span>Used · Resets in</h3>
      <div class="list">${list.filter(a=>normalizeAgent(a.provider)===t).map(a=>{
        const [s,label]=ACCOUNT_MAP[a.state]||["idle",a.state];
        const open=state.panes.filter(p=>p.profile===a.id);
        return `<article class="account"><div class="row"><b class="clip">${esc(a.name)}</b>${a.plan_type?`<span class="tag blue">${esc(a.plan_type)}</span>`:""}
          <span class="grow"></span><span class="status ${stInfo(s)[1]}"><i class="dot"></i>${esc(label)}</span></div>
          <div class="clip small">${esc([a.account_hint,open.length?open.length+" open":"",a.tokens_in+a.tokens_out?fmtTokens(a.tokens_in+a.tokens_out)+" tok":""].filter(Boolean).join(" · "))}</div>
          ${meter(a.window_5h)}${meter(a.window_weekly)}${!a.window_5h&&!a.window_weekly?`<small>${a.quota_pct!=null?Math.round(a.quota_pct)+"% remaining":"Usage unavailable"}</small>`:""}
          ${open.map(p=>`<button class="link" data-act="focus" data-id="${p.id}">${ic("right","s14")}<span class="clip">${esc(p.project_name)}</span></button>`).join("")}</article>`;
      }).join("")}</div>`).join("")||empty("user","No connected accounts","Add accounts in desktop settings.")}`;
}

function openSpawn(target){
  const all=projectList(), pr=all.find(t=>t.id===Number(target))||all[0];
  if(!pr)return;
  const agent=paneAgentKey(currentPane()||{});
  modal={type:"spawn",target:pr.id,agent:providers[agent]&&agent!=="shell"?agent:"codex",account:""};
  refreshSessions(pr);
}
function refreshSessions(pr){
  post(`/api/project/${pr.root||pr.id}/sessions/refresh`).catch(()=>showToast("Couldn't refresh sessions"));
}
function opts(items,id){
  return items.map(o=>`<option value="${esc(o.id)}" ${o.id===id?"selected":""}>${esc(o.name)}</option>`).join("");
}
function spawnSheet(){
  const list=projectList(), pr=list.find(o=>o.id===modal.target);
  if(!pr)return empty("folder","Project unavailable");
  const profiles=state.profiles.filter(a=>accountReady(a)&&normalizeAgent(a.provider)===modal.agent);
  const sessions=(pr.sessions||[]).filter(s=>normalizeAgent(s.agent)===modal.agent);
  return `<div class="stack">
    <label>Project or worktree<select id="project">${opts(list,modal.target)}</select></label>
    <div class="segment">${Object.entries(providers).map(([k,name])=>`<button class="${on(k===modal.agent)}" data-act="choose" data-id="${k}">${agentTile(k)}${k==="antigravity"?"Agy":k==="claude"?"Claude":name}</button>`).join("")}</div>
    ${profiles.length?`<label>Account<select id="account"><option value="">Desktop default</option>${opts(profiles,modal.account)}</select></label>`:""}
    <button class="primary" data-act="spawn">${ic("plus")} ${modal.agent==="shell"?"Open terminal":"Start "+providers[modal.agent]+" chat"}</button>
    ${modal.agent==="shell"?"":`<div class="spread">Recent sessions<button class="link" data-act="refresh">Refresh</button></div>
    <div class="list">${sessions.map((s,i)=>`<button class="rowbtn" data-act="resume" data-id="${i}">${ic("history")}<span class="grow clip">${esc(s.title||s.id)}<small>${esc(s.profile||s.agent)}</small></span><small>${esc(s.age)}</small></button>`).join("")||'<div class="section">No recent sessions</div>'}</div>`}
    </div>`;
}
function settingsSheet(){
  const size=(key,title)=>`<div class="spread">${title}<div class="row"><button class="btn" data-act="smaller" data-id="${key}" aria-label="Decrease ${title}">−</button><span class="mono">${prefs[key]}px</span><button class="btn" data-act="larger" data-id="${key}" aria-label="Increase ${title}">+</button></div></div>`;
  return `<div class="stack"><div class="row small">${ic("monitor")}${esc(hostTitle())}<span class="grow"></span>${connected?"Connected":"Reconnecting…"}</div>
    <div class="spread">Appearance<button class="btn" data-act="toggle-theme">${ic("moon")} ${prefs.theme==="dark"?"Dark":"Light"}</button></div>
    ${size("chatSize","Chat text")}${size("fontSize","Terminal text")}
    <div class="spread">Wrap terminal lines<button class="btn" data-act="toggle-wrap">${prefs.wrap?"On":"Off"}</button></div>
    <button class="btn danger" data-act="disconnect">Disconnect device</button></div>`;
}
function sheet(){
  if(!modal)return "";
  const p=byId(modal.pane);
  let title="",body="";
  if(modal.type==="spawn"){title="New session";body=spawnSheet();}
  else if(modal.type==="settings"){title="Settings";body=settingsSheet();}
  else if(modal.type==="disconnect"){title="Disconnect this browser?";body='<div class="stack"><p class="muted">You will need a new pairing code to reconnect. To revoke access, remove this device in Settings → Phone on desktop.</p><button class="btn danger" data-act="unpair">Disconnect</button></div>';}
  else if(!p){title="Session closed";body="This session is no longer open.";}
  else if(modal.type==="switch"){
    title="Switch account";
    const candidates=healthyProfilesFor(p).filter(a=>providers[normalizeAgent(a.provider)]&&normalizeAgent(a.provider)!=="shell");
    body=`<div class="small">Current · ${esc(accountName(p))}</div>${[false,true].map(cross=>{
      const choices=candidates.filter(a=>(normalizeAgent(a.provider)!==paneAgentKey(p))===cross);
      return choices.length?`<h3 class="section">${cross?"Hand off to another provider":"Resume this session"}</h3><div class="list">${choices.map(a=>`<button class="rowbtn" data-act="switch-to" data-id="${esc(a.id)}">${agentTile(a.provider)}
        <span class="grow clip">${esc(a.name)}<small>${esc(a.account_hint||a.provider)}</small></span>
        <small>${esc([a.window_5h,a.window_weekly].filter(w=>w?.used_pct!=null).map(w=>(/^weekly$/i.test(w.label)?"Wk":w.label)+" "+Math.round(w.used_pct)+"%").join(" · "))}</small>${ic("right","s14")}</button>`).join("")}</div>`:"";
    }).join("")}${candidates.length?"":empty("user","No available accounts") }`;
  }else if(modal.type==="more"){
    title="Session actions";
    const actions=[["history","history","View history"],["copy","copy","Copy recent output"],["fullscreen","expand",full?"Exit focus":"Focus view"]];
    if(attn(p)&&!p.prompt&&!p.read_only)actions.push(p.rate_limit?["dismiss_limit","check","Dismiss limit"]:["seen","check","Mark seen"]);
    if(!p.read_only)actions.push(["close","x","Close session"]);
    body=`<div class="list">${actions.map(([act,svg,name])=>`<button class="rowbtn ${act==="close"?"danger":""}" data-act="${act}">${ic(svg)}${name}</button>`).join("")}</div>`;
  }else if(modal.type==="history"){
    title="Session history";
    body=`<pre class="history ${p.chat?"":"mono"}">${esc(modal.history??"Loading…")}</pre>`;
  }else if(modal.type==="close"){
    title="Close session?";
    body=`<div class="stack"><b class="clip">${esc(paneName(p))}</b><p class="muted">This also closes the session on desktop. Running work may be interrupted.</p><button class="btn danger" data-act="confirm-close">Close session</button></div>`;
  }
  return `<div class="scrim"><section class="sheet ${modal.type==="history"?"wide":""}" role="dialog" aria-modal="true" aria-label="${esc(title)}"><header class="spread"><h2>${esc(title)}</h2>${icon("close-settings","x","Close")}</header><div class="sheetbody">${body}</div></section></div>`;
}

// Replace only changed regions. Leave the focused composer, active IME and
// native select intact during token streaming, including unrelated pane updates.
function patch(el,html,key=""){
  if(!el||el._html===html&&el._key===key)return false;
  const keep=el._key===key;
  const details=new Map();
  if(keep)el.querySelectorAll("details[data-keep]").forEach(d=>details.set(d.dataset.keep,d.open));
  const y=keep?el.scrollTop:0, x=keep?el.scrollLeft:0;
  el.innerHTML=html;el._html=html;el._key=key;
  el.scrollTop=y;el.scrollLeft=x;
  el.querySelectorAll("details[data-keep]").forEach(d=>{if(details.has(d.dataset.keep))d.open=details.get(d.dataset.keep);});
  return true;
}
let rendered="", dockSnapshot="", previousModal=null;
function patchHeaderDots(){
  root.querySelectorAll(".conn").forEach(el=>{
    el.className="dot conn "+(connected?"ok":"warn");
    el.title=connected?"Connected":"Reconnecting…";
  });
  root.querySelectorAll("[data-act=send-prompt]").forEach(b=>b.disabled=!connected||sending);
}
function scrollState(){
  const feed=$("term-body");
  if(feed&&$("latest"))$("latest").style.display=feed.scrollHeight-feed.clientHeight-feed.scrollTop>65?"flex":"none";
}
function fitInput(){
  const inp=$("prompt-input");
  if(inp){inp.style.height="auto";inp.style.height=inp.scrollHeight+"px";}
}
function render(){
  if(!state){
    rendered="";previousModal=null;
    root.innerHTML=!token?pairingScreen():`<div class="empty" style="height:100%">${ic("notch","spin")}<h2>${reconnecting?"Reconnecting…":"Connecting…"}</h2>
      <button class="btn" data-act="unpair">Use a different pairing code</button></div>`;
    return;
  }
  const p=currentPane();
  const key=tab==="live"?tab+":"+p?.id:tab;
  const fresh=key!==rendered;
  if(!p)full=false;
  const frame=document.createElement("template");
  frame.innerHTML=chrome();
  if(!rendered){
    root.replaceChildren(frame.content);
    root.insertAdjacentHTML("beforeend",'<div id="overlay"></div>');
  }else{
    for(const name of [".bnav",".recent",".top",".railfoot"]){
      const el=root.querySelector(name),replacement=frame.content.querySelector(name);
      patch(el,replacement.innerHTML);
    }
    root.querySelector(".app").classList.toggle("full",full);
  }
  const content=$("content");
  if(tab==="live"&&p){
    const tmp=document.createElement("template");
    tmp.innerHTML=live();
    if(fresh){
      content.replaceChildren(tmp.content);
      $("term-body").onscroll=scrollState;
    }else{
      for(const name of [".tabs",".sessionmeta"]){
        patch(content.querySelector(name),tmp.content.querySelector(name).innerHTML);
      }
    }
    const feed=$("term-body");
    const atEnd=fresh||feed.scrollHeight-feed.scrollTop-feed.clientHeight<55;
    if(!fresh){
      const next=tmp.content.querySelector("#term-body");
      feed.className=next.className;
      patch(feed,next.innerHTML,key);
    }
    const nextDock=tmp.content.querySelector("#dock")?.innerHTML||$("dock").innerHTML;
    if(fresh||nextDock!==dockSnapshot){
      const old=$("prompt-input"),focused=old&&document.activeElement===old;
      if(!fresh){
        const newDock=tmp.content.querySelector("#dock");
        const replacement=newDock.querySelector("#prompt-input");
        if(old&&replacement){
          old.placeholder=replacement.placeholder;
          replacement.replaceWith(old);
        }
        $("dock").replaceChildren(...newDock.childNodes);
      }
      dockSnapshot=nextDock;
      const inp=$("prompt-input");
      if(inp){
        if(fresh||!old)inp.value=drafts.get(p.id)||"";
        if(focused)inp.focus({preventScroll:true});
        fitInput();
      }
    }
    if(fresh)content.querySelector(".tabs .on")?.scrollIntoView({block:"nearest",inline:"nearest"});
    if(atEnd)feed.scrollTop=feed.scrollHeight;
    scrollState();
  }else{
    if(fresh)content.innerHTML='<div class="scroll"><div class="page"></div></div>';
    const page=content.querySelector(".page");
    if(!fresh&&tab==="projects")patch($("project-list"),projectRows(),projectQuery);
    else patch(page,tab==="live"?live():({projects,overview,inbox,accounts})[tab]());
  }
  rendered=key;
  const overlay=$("overlay");
  if(previousModal!==modal||modal?.type!=="history")patch(overlay,sheet());
  if(modal&&!previousModal)overlay.querySelector("button")?.focus({preventScroll:true});
  root.querySelector(".app").inert=!!modal;
  previousModal=modal;
  patchHeaderDots();
}
function updateUI(){render();}
function activate(id){
  if(!byId(id))return;
  tab="live";selectedPaneId=Number(id);modal=opening=null;showQuickKeys=false;
}
async function send(){
  const el=$("prompt-input");
  if(!el||sending||!connected)return;
  const id=Number(el.dataset.pane), text=el.value;
  if(byId(id)?.chat&&!text.trim())return;
  sending=true;patchHeaderDots();
  try{
    await input(id,"",text,true);
    if(drafts.get(id)===text)drafts.delete(id);
    if($("prompt-input")===el&&el.value===text){el.value="";fitInput();}
    const feed=$("term-body");if(feed&&currentPane()?.id===id)feed.scrollTop=feed.scrollHeight;
  }finally{sending=false;patchHeaderDots();}
}
async function launch(resume){
  const {target,agent,account}=modal;
  const pr=projectList().find(x=>x.id===target);
  const saved=resume!=null?pr?.sessions?.filter(s=>normalizeAgent(s.agent)===agent)[Number(resume)]:null;
  if(resume!=null&&!saved)return;
  if(saved?.live_pane&&byId(saved.live_pane)){activate(saved.live_pane);return;}
  opening={project:target,agent,before:new Set(state.panes.map(p=>p.id)),until:Date.now()+15000};
  const body={project_id:target,agent,profile_id:saved?saved.profile||null:account||null};
  if(saved)body.session_id=saved.id;
  try{
    await post(saved?"/api/session/resume":"/api/pane/spawn",body);
    modal=null;tab="live";selectOpenedPane();showToast(saved?"Resume requested":"Session requested");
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
  else if(act==="open-settings")modal={type:"settings"};
  else if(act==="close-settings")modal=null;
  else if(act==="open-spawn")openSpawn(id||p?.project_id);
  else if(act==="refresh")refreshSessions(projectList().find(t=>t.id===modal.target));
  else if(act==="choose"){modal.agent=id;modal.account="";}
  else if(act==="spawn"||act==="resume")await launch(id);
  else if(act==="switch"||act==="more"||act==="close"||act==="disconnect")modal={type:act,pane};
  else if(act==="switch-to"){
    await post(`/api/pane/${pane}/switch-profile`,{profile_id:id});modal=null;showToast("Switch requested");
  }else if(act==="confirm-close"){
    await post(`/api/pane/${pane}/close`);modal=null;drafts.delete(pane);
  }else if(act==="copy"){
    const message=p.chat?.items.find(m=>String(m.id)===id);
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
  else if(act==="keys")showQuickKeys=!showQuickKeys;
  else if(act==="key")await input(pane,"",keys[id],false);
  else if(act==="send-prompt"){await send();return;}
  else if(act==="latest"){$("term-body").scrollTop=$("term-body").scrollHeight;return;}
  else if(act==="provider")provider=id;
  else if(act==="filter")filter=id;
  else if(act==="inbox-filter")inboxFilter=id;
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
  render();
}
function fail(err){showToast(err.message||"Connection failed");}
root.addEventListener("submit",e=>{
  e.preventDefault();
  if(e.target.id==="pair-form")doPair($("p-code").value,$("p-name").value);
});
root.addEventListener("click",e=>{
  if(e.target.classList.contains("scrim")){modal=null;render();return;}
  const b=e.target.closest("button[data-act]");
  if(!b||b.disabled||b.dataset.pending)return;
  b.dataset.pending="true";
  action(b).catch(fail).finally(()=>delete b.dataset.pending);
});
root.addEventListener("input",e=>{
  const el=e.target;
  if(el.id==="prompt-input"){drafts.set(Number(el.dataset.pane),el.value);fitInput();}
  if(el.id==="proj-search"){projectQuery=el.value;patch($("project-list"),projectRows(),projectQuery);}
});
root.addEventListener("change",e=>{
  const el=e.target;
  if(el.id==="project"){modal.target=Number(el.value);refreshSessions(projectList().find(t=>t.id===modal.target));render();}
  if(el.id==="account")modal.account=el.value;
  if(el.dataset.action){
    const p=currentPane();
    if(el.value&&p)input(p.id,el.dataset.action,el.value).catch(fail);
  }
});
document.addEventListener("keydown",e=>{
  if(e.isComposing)return;
  if(e.key==="Escape"&&(modal||full)){if(modal)modal=null;else full=false;render();return;}
  if(e.key==="Enter"&&e.target.id==="prompt-input"&&!e.shiftKey&&(!matchMedia("(pointer:coarse)").matches||e.metaKey||e.ctrlKey)){
    e.preventDefault();send().catch(fail);
  }
});
if(urlPair)doPair(urlPair,draftName);
else{render();if(token)startLive();}
