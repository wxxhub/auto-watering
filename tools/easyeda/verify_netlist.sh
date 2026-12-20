#!/usr/bin/env bash
# 从嘉立创EDA网页导出当前原理图网表，与 pcb_netlist.json 逐网络比对。
# 网表是编辑器异步重算的：脚本会反复读取，直到连续两次结果一致再比对。
# 用法：tools/easyeda/verify_netlist.sh <Orca browserPageId>
set -euo pipefail
PAGE="$1"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
JS='(async()=>{const eda=window._EXTAPI_ROOT_;let raw="",prev=null;for(let i=0;i<20&&raw!==prev;i++){prev=raw;await new Promise(r=>setTimeout(r,1000));raw=await eda.sch_Netlist.getNetlist()}const n=JSON.parse(raw);const nets={};for(const c of Object.values(n.components)){const d=c.props.Designator;for(const p of Object.values(c.pinInfoMap)){const k=p.net||"(none)";(nets[k]=nets[k]||[]).push(d+":"+p.number)}}return JSON.stringify(nets)})()'
orca eval --page "$PAGE" --expression "$JS" --json | ROOT="$ROOT" python3 -c '
import json, os, sys
d = json.load(sys.stdin)
if not d.get("ok"): sys.exit(f"eval failed: {d}")
got = json.loads(d["result"]["result"])
exp = {n["name"]: n["nodes"] for n in json.load(open(os.environ["ROOT"] + "/pcb_netlist.json"))["nets"]}
norm = lambda xs: sorted(x.split("(")[0].replace(":+", ":1").replace(":-", ":2") for x in xs)
bad = 0
for k in sorted((set(exp) | set(got)) - {"(none)"}):
    e, g = norm(exp.get(k, [])), sorted(got.get(k, []))
    if e == g: print("OK  ", k, g)
    else: bad += 1; print("DIFF", k, "expected=", e, "got=", g)
print("未连接引脚（应全部为 ESP32 未用脚）:", sorted(got.get("(none)", [])))
print("ALL MATCH" if not bad else f"{bad} NET(S) MISMATCH"); sys.exit(1 if bad else 0)
'
