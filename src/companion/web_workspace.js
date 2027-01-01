// Match Flutter's navigation projection. Branch sessions are writable. A
// read-only worker is reachable from its chat parent instead of Projects.
function forNavigation(snapshot){
  const panes=new Map(snapshot.panes.map(p=>[p.id,p]));
  const branches=new Set(),workers=new Set(),hidden=new Set(),delegated=new Set();
  for(const p of panes.values()){
    for(const task of p.chat?.agents||[]){
      if(task.native||!/^worker-\d+$/.test(task.key))continue;
      const id=Number(task.key.slice(7)),child=panes.get(id);
      if(child&&(!child.read_only||child.parent_pane!==p.id))continue;
      workers.add(id);
      if(task.branch&&task.branch!==p.branch)branches.add([p.parent_project_id??p.project_id,task.branch].join("/"));
    }
  }
  for(const child of panes.values()){
    const parent=panes.get(child.parent_pane);
    if(!child.read_only||!parent?.chat||child===parent)continue;
    hidden.add(child.id);delegated.add(child.project_id);
    if(workers.has(child.id))continue;
    workers.add(child.id);
    const task={key:"worker-"+child.id,title:paneName(child),provider:child.provider,branch:child.branch,
      label:effectivePaneLabel(child),activity:[],response:child.output,
      tone:({running:"live",done:"done",failed:"error",needs_input:"waiting",rate_limited:"waiting"})[effectivePaneStatus(child)]||"quiet"};
    panes.set(parent.id,{...parent,chat:{...parent.chat,agents:[...(parent.chat.agents||[]),task]}});
  }
  if(!workers.size)return snapshot;
  const visible=[...panes.values()].filter(p=>!hidden.has(p.id));
  const occupied=new Set(visible.map(p=>p.project_id));
  const sessions=pr=>(pr.sessions||[]).filter(s=>!workers.has(s.live_pane));
  const projects=snapshot.projects.map(pr=>({...pr,sessions:sessions(pr),worktrees:(pr.worktrees||[]).flatMap(t=>{
    const keep=sessions(t);
    const managed=delegated.has(t.id)||keep.length!==(t.sessions||[]).length||branches.has(pr.id+"/"+t.branch);
    return managed&&!occupied.has(t.id)&&!keep.length?[]:[{...t,sessions:keep}];
  })}));
  return {...snapshot,panes:visible,projects};
}

const taskPending=a=>["live","waiting"].includes(a.tone)||["asking_parent","needs_input","ready","queued","retrying","paused"].includes(a.state);
function agentOrder(tasks){
  const children=new Map(),stack=[...tasks],seen=new Set(),order=[];
  for(const task of tasks){
    if(!task.parent_key)stack.push(task);
    else{
      if(!children.has(task.parent_key))children.set(task.parent_key,[]);
      children.get(task.parent_key).push(task);
    }
  }
  while(stack.length){
    const a=stack.pop();
    if(seen.has(a.key))continue;
    seen.add(a.key);
    order.push(a);
    stack.push(...children.get(a.key)||[]);
  }
  return order;
}
function taskTime(seconds){
  if(seconds==null)return "";
  const pad=n=>String(n).padStart(2,"0"), mins=Math.floor(seconds/60);
  return (mins<60?mins:Math.floor(mins/60)+":"+pad(mins%60))+":"+pad(seconds%60);
}
const agentTitle=a=>a.title?.trim()||a.kind||"Agent";
const agentMeta=a=>[a.key.startsWith("worker-")?"#"+a.key.slice(7):"",providers[normalizeAgent(a.provider)]||a.provider,
  a.workspace||a.kind,taskTime(a.seconds)].filter(Boolean).join(" · ");
function agentsPanel(m,c){
  const tasks=(c.agents||[]).filter(a=>matches([a.title,a.key,a.label,a.provider,a.model,a.workspace,a.branch,a.kind].join(" ")));
  const active=agentOrder(tasks.filter(taskPending)),history=agentOrder(tasks.filter(a=>!taskPending(a)));
  m.pages=[...active,...history].map(a=>a.key);
  function section(label,items){
    if(!items.length)return "";
    return lbl(label+" · "+items.length)+items.map(a=>{
      const depth=Math.min(3,Math.max(a.parent_key?1:0,(a.depth||1)-1));
      return B("agent-detail",'<span style="margin-left:'+depth*12+'px">'+agentTile(a.provider)+'</span>'+
        g('<b>'+esc(agentTitle(a))+'</b>'+sub(agentMeta(a)))+agentState(a)+i("CARET_RIGHT"),"agent-entry",a.key);
    }).join("");
  }
  return searchBox("Find an agent")+(section("Active",active)+section("History",history)||sub("No matching agents"));
}

function toolbar(p){
  const c=p.chat,agents=c?.agents||[],live=agents.filter(a=>a.tone==="live").length,waiting=agents.filter(taskPending).length;
  const activity=live?live+" running":waiting?waiting+" waiting":"";
  const queue=c?.queued&&!p.read_only?B("queue",i(c.queue_paused?"PAUSE":"QUEUE")+c.queued+
    '<span class="wide">'+(c.queue_paused?"paused":"queued")+'</span>',c.queue_paused?"amber":"blue","","Queue"):"";
  const team=agents.length?B("agents",i("USERS_THREE")+'<span>Agents</span>'+
    (activity?'<b class="'+(live?"blue":"amber")+'">'+activity+'</b>':" · "+agents.length),"agents","","Agents · "+(activity||agents.length)):"";
  const plan=c&&(c.plan.length||c.proposal)?B("plan",i("LIST_CHECKS")+(c.plan.length?
    c.plan.filter(s=>s.status==="done").length+"/"+c.plan.length:"Plan"),"","","Plan"):"";
  const branch=p.branch||p.project_name;
  const info=queue+team+plan||row(i("GIT_BRANCH")+clip(branch),"mono");
  return row((full?icon("fullscreen","CORNERS_IN","Exit focus"):"")+row(info,"tools g")+(c?icon("find","MAGNIFYING_GLASS","Find in chat"):"")+
    icon("more","DOTS_THREE","Session actions"),"toolbar");
}
function chatHead(p){
  if(full)return toolbar(p);
  const head=icon("back","CARET_LEFT","Back to projects")+
    B("sessions",g(row(clip(p.project_name)+i("CARET_DOWN"))+sub(paneName(p))),"switcher g","","Switch session")+
    B("open-settings",'<span class="dot '+(connected?"green":"amber")+'"></span>'+i(connected?"DESKTOP":"WIFI_SLASH"),
      "host","",connected?hostTitle():"Reconnecting")+icon("open-spawn","PLUS_CIRCLE","New or resume session","blue",p.project_id);
  return '<header class="chathead">'+head+'</header>'+toolbar(p);
}
function sessionStatus(p){
  if(p.rate_limit)return "limited";
  if(p.prompt||p.status==="needs_input")return "input";
  if(["failed","error"].includes(p.status))return "failed";
  if(busy(p))return "running";
  if(attn(p))return "unread";
  return "";
}
const statusLabels={running:"Running",unread:"Unread",input:"Needs input",failed:"Failed",limited:"Rate limited"};
function activityBar(){
  return row(Object.keys(statusLabels).map(k=>{
    const n=state.panes.filter(p=>sessionStatus(p)===k).length;
    if(!n)return "";
    const glyph=k==="running"?'<span class="spin"></span>':i(({unread:"CHECK_CIRCLE",input:"WARNING_CIRCLE",failed:"X_CIRCLE",limited:"CLOCK"})[k]);
    return B("activity",glyph+n,k,k,statusLabels[k]+" · "+n);
  }).join(""),"activity");
}
function hit(p){
  const status=sessionStatus(p), account=accountName(p);
  const label=status?'<span class="sep">·</span><span class="'+status+'">'+statusLabels[status]+'</span>':"";
  return B("focus",agentTile(paneAgentKey(p),20)+g('<span class="clip name">'+esc(paneName(p))+'</span><small>'+
    clip(account)+label+'</small>')+(p.read_only?i("LOCK_SIMPLE"):""),"hit"+on(p.id===selectedPaneId),p.id);
}
function topBar(){
  const projects=tab==="projects";
  return row(g("<h1>"+(projects?"Projects":"Settings")+"</h1>")+
    (projects?activityBar()+icon("search","MAGNIFYING_GLASS","Search"):icon("events","CLOCK_COUNTER_CLOCKWISE","Recent activity")),"title");
}
function nav(){
  return [["live","Live",i("CHATS")],["projects","Projects",i("FOLDER")],["settings","Settings",i("GEAR_SIX")]].map(([key,label,glyph])=>
    '<button data-act="tab" data-tab="'+key+'" class="'+on(tab===key)+'"'+(tab===key?' aria-current="page"':"")+'>'+glyph+label+'</button>').join("");
}
function settingsPage(){
  const ready=state.profiles.filter(accountReady).length;
  return box(item("open-settings","DESKTOP",hostTitle(),"",connected?"Connected":"Reconnecting…"))+
    box(item("accounts","USER_CIRCLE","Accounts","",ready+" of "+state.profiles.length+" available")+
    row(g("Failover mode")+sub(state.failover_mode),"item"))+
    lbl("Appearance")+seg("theme",[["dark","Dark"],["light","Light"],["system","System"]],prefs.theme)+
    box(settingsSheet());
}
const repoViews=[["changes","Changes"],["commits","Commits"],["requests","PR / MR"],["issues","Issues"],["runs","CI/CD"]];
async function loadRepo(m,view){
  const serial=++m.serial;
  Object.assign(m,{view,loading:true,error:"",data:null,query:""});render();
  try{
    const data=await post("/api/project/history",{pane:m.pane,view});
    if(m.serial===serial)m.data=data;
  }catch(e){if(m.serial===serial)m.error=e.message;}
  finally{if(m.serial===serial)m.loading=false;}
}
function repoPanel(m){
  const jobs=typeof m.view==="object";
  const bar=jobs?B("repo-view",i("CARET_LEFT")+"Runs","chip","runs"):
    row(repoViews.map(([id,t])=>B("repo-view",t,"chip"+on(m.view===id),id)).join(""),"repo-views");
  if(m.loading)return bar+sub("Loading…");
  if(m.error)return bar+'<p class="error">'+esc(m.error)+'</p>';
  const list=m.data?.rows||[];
  return bar+searchBox("Filter "+(jobs?"jobs":repoViews.find(([k])=>k===m.view)[1].toLowerCase()))+
    (list.filter(r=>matches([r.title,r.author,r.sha,r.branch,r.stage,r.status,r.number,r.labels].join(" "))).map(r=>{
      const meta=[r.number?"#"+r.number:"",r.status,r.branch,r.sha,r.stage,r.author,r.checks,r.labels].filter(Boolean).join(" · ");
      if(m.view==="runs")return item("repo-job","GIT_FORK",r.title,r.id,meta);
      return '<div class="repo-entry">'+esc(r.title)+sub(meta)+
        (r.body?'<p>'+esc(r.body)+'</p>':"")+(r.steps||[]).map(([label,status])=>row(g(esc(label))+sub(status))).join("")+'</div>';
    }).join("")||sub(list.length?"No matches":"No entries"))+(m.data?.more?sub("More on desktop"):"");
}
