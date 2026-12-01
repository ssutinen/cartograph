use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const BUDGET: u64 = 15 * 1024 * 1024;

pub fn run(graph_path: &Path, out_path: &Path, sources_dir: Option<&Path>) -> Result<Value, String> {
    let graph: Value = serde_json::to_value(&crate::model::Graph::from_db(graph_path)?)
        .map_err(|e| format!("serialize graph: {e}"))?;
    let sources_dir = sources_dir
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| graph_path.parent().map(|p| p.join("sources")).unwrap_or_else(|| PathBuf::from("sources")));
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    let mut sources_total = 0u64;
    if sources_dir.is_dir() {
        collect_sources(&sources_dir, &sources_dir, &mut sources, &mut sources_total)?;
    }
    let graph_text = serde_json::to_string(&graph).map_err(|e| e.to_string())?;
    let payload = json!({
        "formatVersion": graph.get("formatVersion").cloned().unwrap_or(json!(1)),
        "generator": graph.get("generator").cloned().unwrap_or(json!({"name":"carto"})),
        "graphGz": b64_gzip(graph_text.as_bytes()),
        "sourcesGz": sources,
        "sourcesDir": if sources_dir.is_dir() { sources_dir.to_string_lossy().to_string() } else { String::new() },
        "budgetBytes": BUDGET,
    });
    let mut payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    payload_json = payload_json.replace("</", "<\\/");
    let html = TEMPLATE.replace("__PAYLOAD__", &payload_json);
    let over_budget = html.len() as u64 > BUDGET;
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let mut f = std::fs::File::create(out_path).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    f.write_all(html.as_bytes()).map_err(|e| format!("write html: {e}"))?;
    Ok(json!({
        "ok": true,
        "out": out_path.to_string_lossy(),
        "bytes": html.len(),
        "budgetBytes": BUDGET,
        "overBudget": over_budget,
        "sourcesInlined": sources_total,
        "nodes": graph.get("nodes").and_then(|n| n.as_object()).map(|o| o.len()).unwrap_or(0),
        "edges": graph.get("edges").and_then(|e| e.as_array()).map(|a| a.len()).unwrap_or(0),
    }))
}

fn collect_sources(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>, total: &mut u64) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_sources(root, &p, out, total)?;
        } else if let Ok(rel) = p.strip_prefix(root) {
            let bytes = std::fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
            *total += 1;
            out.insert(
                crate::model::path_to_string(rel),
                b64_gzip(&bytes),
            );
        }
    }
    Ok(())
}

fn b64_gzip(data: &[u8]) -> String {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    let mut enc = GzEncoder::new(Vec::new(), Compression::best());
    enc.write_all(data).expect("gzip write");
    let gz = enc.finish().expect("gzip finish");
    b64_encode(&gz)
}

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

const TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>cartograph</title>
<style>
:root { --bg:#0f1115; --panel:#161a22; --panel2:#1c212b; --line:#2a3140; --fg:#d7dde8; --dim:#8a93a5; --acc:#4c8dff; }
* { box-sizing:border-box; }
html,body { margin:0; height:100%; background:var(--bg); color:var(--fg); font:13px/1.45 -apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif; }
#app { display:grid; grid-template-columns:280px 1fr 340px; grid-template-rows:1fr 26px; height:100vh; }
#left { grid-row:1; background:var(--panel); border-right:1px solid var(--line); display:flex; flex-direction:column; overflow:hidden; }
#center { grid-row:1; position:relative; overflow:hidden; }
#right { grid-row:1; background:var(--panel); border-left:1px solid var(--line); display:none; flex-direction:column; overflow:hidden; }
#right.open { display:flex; }
#status { grid-column:1 / 4; background:var(--panel2); border-top:1px solid var(--line); color:var(--dim); display:flex; align-items:center; gap:14px; padding:0 10px; font-size:12px; white-space:nowrap; overflow:hidden; }
#search { margin:8px; padding:7px 9px; background:var(--panel2); border:1px solid var(--line); color:var(--fg); border-radius:6px; outline:none; width:calc(100% - 16px); }
#search:focus { border-color:var(--acc); }
#searchResults { max-height:220px; overflow:auto; border-bottom:1px solid var(--line); display:none; }
#searchResults div { padding:4px 10px; cursor:pointer; color:var(--dim); }
#searchResults div:hover, #searchResults div.sel { background:var(--panel2); color:var(--fg); }
#tree { flex:1; overflow:auto; padding:4px 0 12px; }
#tree .row { display:flex; gap:5px; align-items:center; padding:2px 8px; cursor:pointer; white-space:nowrap; }
#tree .row:hover { background:var(--panel2); }
#tree .row.sel { background:#223252; }
#tree .tw { color:var(--dim); width:12px; text-align:center; user-select:none; }
#tree .kind { color:var(--dim); font-size:11px; width:64px; flex:none; }
#tree .lbl { overflow:hidden; text-overflow:ellipsis; }
#canvas { position:absolute; inset:0; width:100%; height:100%; display:block; cursor:grab; }
#breadcrumb { position:absolute; top:8px; left:10px; background:rgba(22,26,34,.85); border:1px solid var(--line); border-radius:6px; padding:4px 8px; max-width:70%; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
#breadcrumb a { color:var(--acc); cursor:pointer; text-decoration:none; }
#breadcrumb span.sep { color:var(--dim); margin:0 4px; }
#legend { position:absolute; bottom:8px; left:10px; background:rgba(22,26,34,.85); border:1px solid var(--line); border-radius:6px; padding:5px 9px; color:var(--dim); font-size:11px; }
#legend .sw { display:inline-block; width:18px; height:0; border-top:2px solid #9aa4b5; margin:0 5px 2px 8px; vertical-align:middle; }
#legend .sw.dash { border-top-style:dashed; }
#tabs { display:flex; border-bottom:1px solid var(--line); }
#tabs button { flex:1; background:none; border:none; color:var(--dim); padding:8px 0; cursor:pointer; border-bottom:2px solid transparent; font:inherit; }
#tabs button.on { color:var(--fg); border-bottom-color:var(--acc); }
#detail { flex:1; overflow:auto; padding:10px; }
#detail h3 { margin:0 0 6px; font-size:14px; word-break:break-all; }
#detail .id { color:var(--dim); font-size:11px; word-break:break-all; margin-bottom:8px; }
#detail table { border-collapse:collapse; width:100%; }
#detail td { padding:3px 6px; border-bottom:1px solid var(--line); vertical-align:top; }
#detail td:first-child { color:var(--dim); width:88px; }
#detail pre { background:#0b0e13; border:1px solid var(--line); border-radius:6px; padding:8px; overflow:auto; font:11.5px/1.4 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; max-height:60vh; }
#detail pre .hl { background:#3d3a1f; display:block; }
.depRow { padding:3px 6px; cursor:pointer; border-radius:4px; word-break:break-all; }
.depRow:hover { background:var(--panel2); }
.depRow .t { color:var(--dim); font-size:11px; }
.depRow.inf .t { color:#b08968; }
.tag { display:inline-block; background:var(--panel2); border:1px solid var(--line); border-radius:4px; padding:0 5px; margin:1px 2px 1px 0; font-size:11px; color:var(--dim); }
#viewsBar { border-top:1px solid var(--line); padding:6px 8px; max-height:190px; overflow:auto; }
#viewsBar > button { width:100%; background:var(--panel2); color:var(--fg); border:1px solid var(--line); border-radius:6px; padding:5px; cursor:pointer; margin-bottom:4px; }
.vrow { display:flex; gap:6px; align-items:center; padding:2px; }
.vrow .nm { flex:1; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; cursor:pointer; color:var(--acc); }
.vrow .del { color:var(--dim); cursor:pointer; }
#status button { background:var(--panel2); color:var(--fg); border:1px solid var(--line); border-radius:5px; padding:2px 8px; cursor:pointer; font-size:12px; }
#status button.on { border-color:var(--acc); color:var(--acc); }
</style>
</head>
<body>
<div id="app">
  <div id="left">
    <input id="search" placeholder="search nodes… (fuzzy)">
    <div id="searchResults"></div>
    <div id="tree"></div>
    <div id="viewsBar"><button id="saveView" title="save current view (node, zoom, mode) to localStorage">+ save view</button><div id="viewsList"></div></div>
  </div>
  <div id="center">
    <canvas id="canvas"></canvas>
    <div id="breadcrumb"></div>
    <div id="legend"><span class="sw"></span>certain<span class="sw dash"></span>inferred · click select · double-click drill in · wheel zoom · drag pan</div>
  </div>
  <div id="right">
    <div id="tabs"><button data-tab="deps" class="on">Deps</button><button data-tab="metrics">Metrics</button><button data-tab="source">Source</button></div>
    <div id="detail"></div>
  </div>
  <div id="status"><span id="stView"></span><span id="stCounts"></span><label><input type="checkbox" id="stInferred" checked> inferred edges</label><button id="btnImpact" title="highlight impact set (dependents) of the selection, by hop ring">impact</button><button id="btnSub" title="highlight the used subgraph of the selection and list dead weight">subgraph</button><span id="stMode">mode: explore</span></div>
</div>
<script>window.__CARTO_PAYLOAD__ = __PAYLOAD__;</script>
<script>
"use strict";
const PAYLOAD = window.__CARTO_PAYLOAD__;
let G = null, SRC = {}, CH = {}, PARENT = {}, OUT = {}, IN = {}, BYID = {};
let cur = null, sel = null, zoom = 1, pan = {x:0, y:0}, showInf = true, rects = [];
let mode = "explore", hl = null, rings = null, deadList = null;
const KIND_COLOR = {repo:"#ffffff",workspace:"#7aa2f7",package:"#4c8dff",module:"#9ece6a",file:"#8a93a5",symbol:"#6a5",test:"#e0af68",doc:"#bb9af7",contract:"#f7768e",deployable:"#ff9e64",generated:"#565f89",recipe:"#565f89"};
const $ = s => document.querySelector(s);

async function gunzipB64(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const ds = new DecompressionStream("gzip");
  const buf = await new Response(new Blob([bytes]).stream().pipeThrough(ds)).arrayBuffer();
  return new TextDecoder().decode(buf);
}

async function init() {
  G = JSON.parse(await gunzipB64(PAYLOAD.graphGz));
  for (const k in (PAYLOAD.sourcesGz || {})) SRC[k] = await gunzipB64(PAYLOAD.sourcesGz[k]);
  for (const id in G.nodes) { BYID[id] = G.nodes[id]; CH[id] = []; }
  for (const e of G.edges) {
    if (e.type === "contains") { CH[e.from] = CH[e.from] || []; CH[e.from].push(e.to); PARENT[e.to] = e.from; }
    (OUT[e.from] = OUT[e.from] || []).push(e);
    (IN[e.to] = IN[e.to] || []).push(e);
  }
  for (const id in CH) CH[id].sort();
  cur = G.repo.id;
  buildTree();
  resize();
  window.addEventListener("resize", resize);
  draw();
  applyHash();
  $("#stInferred").addEventListener("change", e => { showInf = e.target.checked; refreshMode(); draw(); });
  $("#btnImpact").addEventListener("click", () => setMode(mode === "impact" ? "explore" : "impact"));
  $("#btnSub").addEventListener("click", () => setMode(mode === "subgraph" ? "explore" : "subgraph"));
  $("#saveView").addEventListener("click", () => { const name = prompt("view name", sel || cur); if (name) saveView(name); });
  renderViews();
  $("#search").addEventListener("input", e => doSearch(e.target.value));
  for (const b of document.querySelectorAll("#tabs button")) b.addEventListener("click", () => { for (const x of document.querySelectorAll("#tabs button")) x.classList.remove("on"); b.classList.add("on"); renderDetail(); });
  const cv = $("#canvas");
  cv.addEventListener("wheel", e => { e.preventDefault(); const f = e.deltaY < 0 ? 1.15 : 1/1.15; zoom = Math.min(8, Math.max(0.2, zoom * f)); draw(); }, {passive:false});
  let drag = null;
  cv.addEventListener("mousedown", e => { const hit = hitTest(e); if (hit) { select(hit); drag = null; } else { drag = {x:e.offsetX, y:e.offsetY, px:pan.x, py:pan.y}; } });
  window.addEventListener("mousemove", e => { if (!drag) return; const cv = $("#canvas"); const r = cv.getBoundingClientRect(); pan.x = drag.px + (e.clientX - r.left - drag.x); pan.y = drag.py + (e.clientY - r.top - drag.y); draw(); });
  window.addEventListener("mouseup", () => drag = null);
  cv.addEventListener("dblclick", e => { const hit = hitTest(e); if (hit && CH[hit] && CH[hit].length) { cur = hit; sel = null; renderAll(); } });
  window.addEventListener("hashchange", applyHash);
}

function fuzzy(term, target) {
  term = term.toLowerCase(); target = target.toLowerCase();
  if (!term) return null;
  let ti = 0, first = -1, last = 0, consec = 0, maxc = 0;
  for (let i = 0; i < target.length && ti < term.length; i++) {
    if (target[i] === term[ti]) {
      if (first < 0) first = i;
      consec = (ti > 0 && last === i - 1) ? consec + 1 : 1;
      maxc = Math.max(maxc, consec); last = i; ti++;
    }
  }
  if (ti < term.length) return null;
  let s = term.length * 10 - (last - first) + maxc * 3;
  if (target.startsWith(term)) s += 20;
  if (target === term) s += 100;
  return s;
}

function doSearch(q) {
  const box = $("#searchResults");
  if (!q.trim()) { box.style.display = "none"; return; }
  const hits = [];
  for (const id in G.nodes) {
    const n = G.nodes[id];
    const s = Math.max(fuzzy(q, id) || -1e9, fuzzy(q, n.label || "") || -1e9);
    if (s > -1e8) hits.push([-s, id]);
  }
  hits.sort((a,b) => a[0]-b[0] || (a[1]<b[1]?-1:1));
  box.innerHTML = "";
  for (const [, id] of hits.slice(0, 40)) {
    const d = document.createElement("div");
    d.textContent = id;
    d.onclick = () => { jumpTo(id); };
    box.appendChild(d);
  }
  box.style.display = "block";
}

function jumpTo(id) {
  if (!BYID[id]) return;
  sel = id;
  location.hash = "node=" + encodeURIComponent(id);
  let p = PARENT[id];
  if (p && !CH[cur].includes(id)) cur = p;
  refreshMode();
  renderAll();
}

function visible() { return (CH[cur] || []).slice(); }

function layout() {
  const vs = visible();
  const cols = Math.max(1, Math.ceil(Math.sqrt(vs.length)));
  const cw = 240, chh = 96;
  rects = [];
  vs.forEach((id, i) => {
    const x = 40 + (i % cols) * cw, y = 60 + Math.floor(i / cols) * chh;
    rects.push({id, x, y, w: 210, h: 64});
  });
  return vs;
}

function resize() {
  const cv = $("#canvas");
  const r = cv.parentElement.getBoundingClientRect();
  cv.width = r.width * devicePixelRatio; cv.height = r.height * devicePixelRatio;
  draw();
}

function draw() {
  const cv = $("#canvas"), ctx = cv.getContext("2d");
  ctx.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0);
  const w = cv.width / devicePixelRatio, h = cv.height / devicePixelRatio;
  ctx.clearRect(0, 0, w, h);
  ctx.save();
  ctx.translate(pan.x, pan.y); ctx.scale(zoom, zoom);
  const vs = layout();
  const inSet = new Set(vs);
  ctx.lineWidth = 1.4;
  for (const e of G.edges) {
    if (e.type === "contains") continue;
    if (!inSet.has(e.from) && !inSet.has(e.to)) continue;
    if (e.confidence === "inferred" && !showInf) continue;
    if (hl && !(hl.has(e.from) && hl.has(e.to))) continue;
    const a = rects.find(r => r.id === e.from), b = rects.find(r => r.id === e.to);
    if (!a || !b) continue;
    ctx.strokeStyle = e.confidence === "inferred" ? "#b08968" : "#5b6578";
    ctx.setLineDash(e.confidence === "inferred" ? [5, 4] : []);
    ctx.beginPath();
    ctx.moveTo(a.x + a.w/2, a.y + a.h/2);
    ctx.lineTo(b.x + b.w/2, b.y + b.h/2);
    ctx.stroke();
  }
  ctx.setLineDash([]);
  for (const r of rects) {
    const n = G.nodes[r.id];
    const c = KIND_COLOR[n.kind] || "#8a93a5";
    ctx.globalAlpha = (!hl || hl.has(r.id)) ? 1 : 0.12;
    ctx.fillStyle = sel === r.id ? "#223252" : "#1c212b";
    ctx.strokeStyle = c;
    if (rings) {
      const ri = rings.findIndex(ring => ring.includes(r.id));
      if (ri > 0) ctx.strokeStyle = ringColor(ri);
    }
    ctx.beginPath(); ctx.roundRect(r.x, r.y, r.w, r.h, 8); ctx.fill(); ctx.stroke();
    ctx.globalAlpha = 1;
    ctx.fillStyle = c;
    ctx.font = "10px sans-serif";
    ctx.fillText(n.kind, r.x + 8, r.y + 15);
    ctx.fillStyle = "#d7dde8";
    ctx.font = "12px sans-serif";
    const lbl = (n.label || r.id);
    ctx.fillText(lbl.length > 30 ? lbl.slice(0, 29) + "…" : lbl, r.x + 8, r.y + 34);
    const outs = (OUT[r.id] || []).length, ins = (IN[r.id] || []).length;
    ctx.fillStyle = "#8a93a5"; ctx.font = "10px sans-serif";
    ctx.fillText("out " + outs + " · in " + ins, r.x + 8, r.y + 52);
  }
  ctx.restore();
  $("#stView").textContent = "view: " + breadcrumbText();
  $("#stCounts").textContent = "graph: " + Object.keys(G.nodes).length + " nodes · " + G.edges.length + " edges · showing " + vs.length + " · zoom " + Math.round(zoom*100) + "%";
}

function breadcrumbText() {
  const chain = [];
  let c = cur;
  while (c) { chain.unshift(c); c = PARENT[c]; }
  return chain.join(" › ");
}

function renderBreadcrumb() {
  const box = $("#breadcrumb");
  box.innerHTML = "";
  let c = cur;
  const chain = [];
  while (c) { chain.unshift(c); c = PARENT[c]; }
  chain.forEach((id, i) => {
    if (i) { const s = document.createElement("span"); s.className = "sep"; s.textContent = "›"; box.appendChild(s); }
    const a = document.createElement("a");
    a.textContent = (G.nodes[id].label || id).toString().slice(0, 40);
    a.onclick = () => { cur = id; sel = null; renderAll(); };
    box.appendChild(a);
  });
}

function ringColor(ri) { return "hsl(" + ((ri * 47) % 360) + " 70% 60%)"; }

function computeImpact(id) {
  const adj = {};
  for (const e of G.edges) {
    if (e.confidence === "inferred" && !showInf) continue;
    (adj[e.to] = adj[e.to] || []).push(e.from);
  }
  const seen = new Set([id]);
  const rings = [[id]];
  let frontier = [id];
  while (frontier.length) {
    const next = [];
    for (const c of frontier) for (const nb of (adj[c] || [])) if (!seen.has(nb)) { seen.add(nb); next.push(nb); }
    if (next.length) { next.sort(); rings.push(next); }
    frontier = next;
  }
  return rings;
}

function computeSubgraph(id) {
  const adj = {};
  for (const e of G.edges) {
    if (e.confidence === "inferred" && !showInf) continue;
    (adj[e.from] = adj[e.from] || []).push(e.to);
  }
  const used = new Set([id]);
  const q = [id];
  while (q.length) { const c = q.pop(); for (const nb of (adj[c] || [])) if (!used.has(nb)) { used.add(nb); q.push(nb); } }
  const p = PARENT[id];
  const dead = p ? (CH[p] || []).filter(c => c !== id && !used.has(c)) : [];
  return { used, dead };
}

function refreshMode() {
  if (mode === "impact" && sel) {
    rings = computeImpact(sel);
    hl = new Set();
    rings.forEach(r => r.forEach(x => hl.add(x)));
    deadList = null;
  } else if (mode === "subgraph" && sel) {
    const sg = computeSubgraph(sel);
    hl = sg.used;
    deadList = sg.dead;
    rings = null;
  } else {
    hl = null; rings = null; deadList = null;
  }
}

function setMode(m) {
  mode = m;
  $("#btnImpact").classList.toggle("on", m === "impact");
  $("#btnSub").classList.toggle("on", m === "subgraph");
  $("#stMode").textContent = "mode: " + m;
  refreshMode();
  renderAll();
}

function viewsKey() { return "carto.views." + G.repo.id; }
function loadViews() { try { return JSON.parse(localStorage.getItem(viewsKey()) || "{}"); } catch (e) { return {}; } }
function saveView(name) {
  const v = loadViews();
  v[name] = { node: sel, cur, zoom, mode, pan };
  localStorage.setItem(viewsKey(), JSON.stringify(v));
  renderViews();
}
function renderViews() {
  const box = $("#viewsList");
  box.innerHTML = "";
  const vs = loadViews();
  for (const name in vs) {
    const row = document.createElement("div");
    row.className = "vrow";
    const nm = document.createElement("span");
    nm.className = "nm";
    nm.textContent = name;
    nm.title = JSON.stringify(vs[name]);
    nm.onclick = () => applyView(name);
    const del = document.createElement("span");
    del.className = "del";
    del.textContent = "\u2715";
    del.onclick = () => { const v = loadViews(); delete v[name]; localStorage.setItem(viewsKey(), JSON.stringify(v)); renderViews(); };
    row.append(nm, del);
    box.appendChild(row);
  }
}
function applyView(name) {
  const v = loadViews()[name];
  if (!v) return;
  if (v.cur) cur = v.cur;
  sel = v.node || null;
  zoom = v.zoom || 1;
  if (v.pan) pan = v.pan;
  mode = v.mode || "explore";
  $("#btnImpact").classList.toggle("on", mode === "impact");
  $("#btnSub").classList.toggle("on", mode === "subgraph");
  $("#stMode").textContent = "mode: " + mode;
  if (sel) location.hash = "node=" + encodeURIComponent(sel);
  refreshMode();
  renderAll();
}

function buildTree() {
  const box = $("#tree");
  box.innerHTML = "";
  const open = new Set([G.repo.id]);
  function row(id, depth) {
    const n = G.nodes[id];
    const kids = CH[id] || [];
    const d = document.createElement("div");
    d.className = "row" + (sel === id ? " sel" : "");
    d.style.paddingLeft = (8 + depth * 14) + "px";
    const tw = document.createElement("span");
    tw.className = "tw";
    tw.textContent = kids.length ? (open.has(id) ? "▾" : "▸") : "·";
    tw.onclick = e => { e.stopPropagation(); if (open.has(id)) open.delete(id); else open.add(id); buildTree(); };
    const k = document.createElement("span"); k.className = "kind"; k.textContent = n.kind;
    const l = document.createElement("span"); l.className = "lbl"; l.textContent = n.label || id; l.title = id;
    d.append(tw, k, l);
    d.onclick = () => { sel = id; cur = PARENT[id] || cur; renderAll(); };
    d.ondblclick = e => { e.stopPropagation(); if (kids.length) { cur = id; sel = null; renderAll(); } };
    box.appendChild(d);
    if (kids.length && open.has(id)) for (const c of kids) row(c, depth + 1);
  }
  row(G.repo.id, 0);
}

function select(id) { sel = id; location.hash = "node=" + encodeURIComponent(id); refreshMode(); renderAll(); }

function renderAll() { buildTree(); renderBreadcrumb(); draw(); renderDetail(); }

function esc(s) { return String(s).replace(/[&<>"]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c])); }

function renderDetail() {
  const box = $("#detail");
  const right = $("#right");
  if (!sel || !G.nodes[sel]) { right.classList.remove("open"); return; }
  right.classList.add("open");
  const n = G.nodes[sel];
  const tab = document.querySelector("#tabs button.on").dataset.tab;
  let html = "<h3>" + esc(n.label || sel) + "</h3><div class='id'>" + esc(sel) + "</div>";
  if (tab === "deps") {
    html += "<div style='margin-bottom:6px'><button class='depRow' id='btnImp2' style='border:1px solid var(--line)'>impact set (dependents)</button> <button class='depRow' id='btnSub2' style='border:1px solid var(--line)'>used subgraph</button></div>";
    if (deadList && deadList.length) {
      html += "<h4>dead weight (" + deadList.length + " siblings unused)</h4>";
      for (const d of deadList) html += "<div class='depRow' data-to='" + esc(d) + "'>" + esc(d) + "</div>";
    }
    html += "<h4>out</h4>";
    for (const e of (OUT[sel] || [])) html += depRow(e.from, e.to, e);
    html += "<h4>in</h4>";
    for (const e of (IN[sel] || [])) html += depRow(e.from, e.to, e);
  } else if (tab === "metrics") {
    html += "<table>";
    const rows = [["kind", n.kind], ["language", n.language], ["path", n.path], ["loc", n.loc], ["span", n.span && n.span.join(" – ")], ["signature", n.signature], ["symbol kind", n.symbol_kind], ["complexity", n.complexity], ["churn", n.churn && (n.churn.commits + " commits, last " + (n.churn.last_touch || "?"))], ["package", n.package], ["declared deps", n.declared_deps && n.declared_deps.join(", ")], ["actual deps", n.actual_deps && n.actual_deps.join(", ")], ["drift", n.drift && n.drift.join(", ")], ["fan in / out", (n.summary ? n.summary.fan_in : "?") + " / " + (n.summary ? n.summary.fan_out : "?")]];
    for (const [k, v] of rows) if (v !== undefined && v !== null && v !== "") html += "<tr><td>" + esc(k) + "</td><td>" + esc(v) + "</td></tr>";
    html += "</table>";
  } else if (tab === "source") {
    const src = n.path && SRC[n.path];
    if (src !== undefined) {
      const lines = src.split("\n");
      let startLine = 0;
      if (n.span) {
        let off = 0;
        for (let i = 0; i < lines.length; i++) { if (off + lines[i].length + 1 > n.span[0]) { startLine = i; break; } off += lines[i].length + 1; }
      }
      let out = "";
      lines.forEach((ln, i) => {
        const hl = n.span && i >= startLine ? " class='hl'" : "";
        out += "<span" + hl + ">" + esc(ln) + "</span>\n";
      });
      html += "<pre id='srcView'>" + out + "</pre>";
      setTimeout(() => { const el = $("#srcView"); if (el) el.scrollTop = Math.max(0, startLine * 15 - 120); }, 0);
    } else if (n.path) {
      html += "<p class='id'>source not inlined (size budget) — fetch sibling: <code>sources/" + esc(n.path) + "</code></p>";
    } else {
      html += "<p class='id'>no source for this node</p>";
    }
  }
  box.innerHTML = html;
  for (const el of box.querySelectorAll(".depRow")) {
    el.onclick = () => jumpTo(el.dataset.to);
  }
  const b2 = box.querySelector("#btnImp2");
  if (b2) b2.onclick = () => setMode("impact");
  const b3 = box.querySelector("#btnSub2");
  if (b3) b3.onclick = () => setMode("subgraph");
}

function depRow(from, to, e) {
  const other = from === sel ? to : from;
  const n = G.nodes[other];
  return "<div class='depRow" + (e.confidence === "inferred" ? " inf" : "") + "' data-to='" + esc(other) + "'>" + esc(other) + " <span class='t'>" + esc(e.type) + (e.reason ? " · " + esc(e.reason) : "") + " · " + esc(e.confidence) + "</span></div>";
}

function hitTest(e) {
  const cv = $("#canvas"), r = cv.getBoundingClientRect();
  const x = (e.clientX - r.left - pan.x) / zoom, y = (e.clientY - r.top - pan.y) / zoom;
  for (let i = rects.length - 1; i >= 0; i--) {
    const b = rects[i];
    if (x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h) return b.id;
  }
  return null;
}

function applyHash() {
  const m = location.hash.match(/node=([^&]+)/);
  if (m) { try { jumpTo(decodeURIComponent(m[1])); } catch (e) {} }
  const v = location.hash.match(/view=([^&]+)/);
  if (v) { try { applyView(decodeURIComponent(v[1])); } catch (e) {} }
}

init().catch(e => {
  document.body.innerHTML = "<pre style='color:#f7768e;padding:20px'>failed to load bundle: " + esc(e.message || String(e)) + "</pre>";
});
</script>
</body>
</html>
"##;
