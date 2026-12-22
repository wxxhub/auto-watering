#!/usr/bin/env python3
"""
自动浇花系统 Grafana 风格本地监控看板（零第三方依赖，纯标准库）。
数据源：
  - docs/trial_telemetry.csv（全部历史遥测）
  - docs/telemetry_events.jsonl（含充放电状态、CHRG/DONE、探头健康等完整字段）
  - docs/.last_mqtt_state.json（最新实时快照）

启动：python3 tools/dashboard.py [--port 8787]
访问：http://127.0.0.1:8787/  或局域网  http://<本机IP>:8787/
"""
import argparse
import csv
import datetime
import json
import os
import re
import socket
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

REPO = os.environ.get("WATERING_ROOT") or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CSV_PATH = os.path.join(REPO, "docs", "trial_telemetry.csv")
JSONL_PATH = os.path.join(REPO, "docs", "telemetry_events.jsonl")
STATE_CACHE = os.path.join(REPO, "docs", ".last_mqtt_state.json")

TZ_CN = datetime.timezone(datetime.timedelta(hours=8))


def parse_ts(ts_str: str):
    if not ts_str:
        return None
    try:
        dt = datetime.datetime.fromisoformat(ts_str)
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=TZ_CN)
        return dt.timestamp()
    except Exception:
        return None


def safe_float(v):
    if v is None or v == "":
        return None
    try:
        return float(v)
    except Exception:
        return None


def safe_int(v):
    if v is None or v == "":
        return None
    try:
        return int(float(v))
    except Exception:
        return None


def load_records():
    """合并 trial_telemetry.csv 与 telemetry_events.jsonl，按时间戳升序去重。"""
    by_ts = {}

    if os.path.exists(CSV_PATH):
        with open(CSV_PATH, "r", encoding="utf-8", errors="replace") as f:
            reader = csv.DictReader(f)
            for row in reader:
                ts_str = (row.get("timestamp") or "").strip()
                epoch = parse_ts(ts_str)
                if epoch is None:
                    continue
                note = (row.get("note") or "").strip()
                reason = ""
                rr = ""
                state = ""
                m_r = re.search(r"mqtt:([a-z0-9_]+)", note)
                if m_r:
                    reason = m_r.group(1)
                elif note.startswith("OFFLINE"):
                    reason = "offline"
                elif note:
                    reason = note.split()[0][:24]
                m_rr = re.search(r"(rst=\d+,\s*wake=\d+)", note)
                if m_rr:
                    rr = m_rr.group(1)
                m_st = re.search(r"\(([^,)]+)", note)
                if m_st and "mqtt:" in note:
                    state = m_st.group(1).strip()

                by_ts[int(epoch)] = {
                    "ts": ts_str,
                    "epoch": epoch,
                    "online": safe_int(row.get("online")) or 0,
                    "battery_v": safe_float(row.get("battery_v")),
                    "battery_pct": safe_int(row.get("battery_pct")),
                    "charge_state": "",
                    "chrg_pin": None,
                    "done_pin": None,
                    "bat_src": "",
                    "moisture_pct": safe_float(row.get("moisture_pct")),
                    "moisture_raw": safe_int(row.get("moisture_raw")),
                    "probe_ok": None,
                    "water_level": (row.get("water_level") or "").strip(),
                    "pump_on": safe_int(row.get("pump_on")) or 0,
                    "daily_count": safe_int(row.get("daily_count")),
                    "rssi_dbm": safe_int(row.get("rssi_dbm")),
                    "uptime_s": safe_int(row.get("uptime_s")),
                    "sleep_enabled": safe_int(row.get("sleep_enabled")),
                    "state": state,
                    "reset_reason": rr,
                    "reason": reason,
                    "note": note,
                }

    if os.path.exists(JSONL_PATH):
        with open(JSONL_PATH, "r", encoding="utf-8", errors="replace") as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                try:
                    ev = json.loads(line)
                except Exception:
                    continue
                ts_str = ev.get("ts") or ""
                epoch = parse_ts(ts_str)
                if epoch is None:
                    continue
                k = int(epoch)
                rec = by_ts.get(k, {})
                rec.update({
                    "ts": ts_str,
                    "epoch": epoch,
                    "online": ev.get("online", 1),
                    "battery_v": safe_float(ev.get("battery_v")),
                    "battery_pct": safe_int(ev.get("battery_pct")),
                    "charge_state": ev.get("charge_state") or rec.get("charge_state", ""),
                    "chrg_pin": ev.get("chrg_pin"),
                    "done_pin": ev.get("done_pin"),
                    "bat_src": ev.get("bat_src") or rec.get("bat_src", ""),
                    "moisture_pct": safe_float(ev.get("moisture_pct")),
                    "moisture_raw": safe_int(ev.get("moisture_raw")),
                    "probe_ok": ev.get("probe_ok"),
                    "water_level": ev.get("water_level") or rec.get("water_level", ""),
                    "pump_on": safe_int(ev.get("pump_on")) or 0,
                    "daily_count": safe_int(ev.get("daily_count")),
                    "rssi_dbm": safe_int(ev.get("rssi_dbm")),
                    "uptime_s": safe_int(ev.get("uptime_s")),
                    "sleep_enabled": safe_int(ev.get("sleep_enabled")),
                    "state": ev.get("state") or rec.get("state", ""),
                    "reset_reason": ev.get("reset_reason") or rec.get("reset_reason", ""),
                    "reason": ev.get("reason") or rec.get("reason", ""),
                    "note": rec.get("note") or f"mqtt:{ev.get('reason','')} ({ev.get('state','')}, {ev.get('reset_reason','')})",
                })
                by_ts[k] = rec

    records = sorted(by_ts.values(), key=lambda x: x["epoch"])
    return records


def load_latest_cache():
    if not os.path.exists(STATE_CACHE):
        return None
    try:
        with open(STATE_CACHE, "r", encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return None


def build_api_payload(range_key: str, from_ts=None, to_ts=None):
    all_records = load_records()
    latest_cache = load_latest_cache()
    now_ts = datetime.datetime.now(TZ_CN).timestamp()

    # 若 .last_mqtt_state.json 比 CSV 最新记录还新（例如刚醒但未触发写行），补一个最新点用于展示
    if latest_cache and latest_cache.get("received_at"):
        c_epoch = parse_ts(latest_cache["received_at"])
        if c_epoch and (not all_records or c_epoch > all_records[-1]["epoch"] + 2):
            d = latest_cache.get("data") or {}
            bat = d.get("battery") or {}
            slp = d.get("sleep") or {}
            all_records.append({
                "ts": latest_cache["received_at"],
                "epoch": c_epoch,
                "online": 1,
                "battery_v": safe_float(bat.get("voltage")),
                "battery_pct": safe_int(bat.get("percent")),
                "charge_state": bat.get("charge_state") or "",
                "chrg_pin": bat.get("chrg_pin"),
                "done_pin": bat.get("done_pin"),
                "bat_src": bat.get("src") or "",
                "moisture_pct": round(float(d.get("moisture") or 0.0) * 100.0, 1),
                "moisture_raw": safe_int(d.get("moisture_raw")),
                "probe_ok": d.get("probe_ok"),
                "water_level": d.get("level") or "",
                "pump_on": 1 if d.get("pump_on") else 0,
                "daily_count": safe_int(d.get("daily_count")),
                "rssi_dbm": safe_int(d.get("rssi")),
                "uptime_s": safe_int(d.get("uptime_s")),
                "sleep_enabled": 1 if slp.get("enabled") else 0,
                "state": d.get("state") or "",
                "reset_reason": d.get("reset_reason") or "",
                "reason": "live_cache",
                "note": f"mqtt:live ({d.get('state','')}, {d.get('reset_reason','')})",
            })

    range_map = {
        "1h": 3600,
        "6h": 6 * 3600,
        "24h": 24 * 3600,
        "3d": 3 * 86400,
        "7d": 7 * 86400,
        "all": None,
    }
    if from_ts is not None and to_ts is not None and to_ts > from_ts:
        records = [r for r in all_records if from_ts <= r["epoch"] <= to_ts]
        win_start, win_end = from_ts, to_ts
    else:
        span = range_map.get(range_key, 24 * 3600)
        if span is not None:
            cutoff = now_ts - span
            records = [r for r in all_records if r["epoch"] >= cutoff]
            win_start, win_end = cutoff, now_ts
        else:
            records = all_records
            win_start = all_records[0]["epoch"] if all_records else now_ts - 3600
            win_end = max(now_ts, all_records[-1]["epoch"]) if all_records else now_ts

    # 健康评估（基于最新快照 + 近期遥测）
    alerts = []
    latest_data = (latest_cache or {}).get("data") or {}
    latest_bat = latest_data.get("battery") or {}
    latest_slp = latest_data.get("sleep") or {}
    last_seen_ts = parse_ts((latest_cache or {}).get("received_at") or "")
    if last_seen_ts is None and all_records:
        last_seen_ts = all_records[-1]["epoch"]
    age_s = int(now_ts - last_seen_ts) if last_seen_ts else None

    sleep_secs = int(latest_slp.get("sleep_secs") or 1800)
    # 若最新状态为 Sleeping(7200s) 等夜间长睡，优先以实际睡眠时长计算预期唤醒与心跳告警阈值
    m_slp = re.search(r"Sleeping\((\d+)s\)", str(latest_data.get("state") or ""))
    if m_slp:
        sleep_secs = int(m_slp.group(1))
    sleep_enabled = bool(latest_slp.get("enabled"))
    max_expected_gap = (sleep_secs + 600) if sleep_enabled else 2400

    if age_s is None:
        alerts.append("尚未收到设备遥测")
    elif age_s > max_expected_gap:
        alerts.append(f"已 {age_s // 60} 分钟未上报（超过预期周期）")

    bv = safe_float(latest_bat.get("voltage"))
    if bv is not None:
        if bv < 3.25:
            alerts.append(f"电池极低 {bv:.2f}V（保护关机线 <3.25V）")
        elif bv < 3.40:
            alerts.append(f"电池偏低 {bv:.2f}V（已禁泵 <3.40V）")

    if latest_data.get("probe_ok") is False:
        alerts.append("土壤探头异常（未插紧或悬空）")
    if latest_data.get("level") and latest_data.get("level") != "Normal":
        alerts.append(f"水箱缺水（{latest_data.get('level')}）")

    rssi = safe_int(latest_data.get("rssi"))
    if rssi is not None and rssi < -80:
        alerts.append(f"Wi-Fi 信号偏弱（{rssi} dBm）")

    # 计算当前时间窗口内的统计（电压变化速率、唤醒次数、浇水次数、异常重启）
    valid_v = [r for r in records if r.get("battery_v") is not None and r["battery_v"] > 2.8]
    v_rate_mv_h = None
    if len(valid_v) >= 2:
        dt_h = (valid_v[-1]["epoch"] - valid_v[0]["epoch"]) / 3600.0
        if dt_h >= 0.25:
            v_rate_mv_h = round((valid_v[-1]["battery_v"] - valid_v[0]["battery_v"]) * 1000.0 / dt_h, 1)

    wake_count = sum(1 for r in records if r.get("reason") == "wakeup" or "wake=4" in (r.get("reset_reason") or ""))
    abnormal_reboots = sum(
        1 for r in records
        if r.get("reason") == "wakeup"
        and r.get("reset_reason")
        and "rst=8" not in r["reset_reason"]
        and "rst=1" not in r["reset_reason"]
    )
    watering_events = sum(1 for r in records if r.get("reason") == "watered" or r.get("pump_on") == 1)

    next_wake_in_s = None
    if sleep_enabled and age_s is not None and str(latest_data.get("state") or "").startswith("Sleeping"):
        next_wake_in_s = max(0, sleep_secs - age_s)

    return {
        "server_time": datetime.datetime.now(TZ_CN).isoformat(),
        "range": range_key,
        "window": {
            "start": win_start,
            "end": win_end,
            "min_ts": all_records[0]["epoch"] if all_records else win_start,
            "max_ts": max(now_ts, all_records[-1]["epoch"]) if all_records else win_end,
        },
        "total_all_records": len(all_records),
        "count": len(records),
        "health": {
            "ok": len(alerts) == 0,
            "alerts": alerts,
            "age_s": age_s,
            "next_wake_in_s": next_wake_in_s,
        },
        "summary": {
            "v_rate_mv_h": v_rate_mv_h,
            "wake_count": wake_count,
            "abnormal_reboots": abnormal_reboots,
            "watering_events": watering_events,
            "v_min": round(min((r["battery_v"] for r in valid_v), default=0), 3) if valid_v else None,
            "v_max": round(max((r["battery_v"] for r in valid_v), default=0), 3) if valid_v else None,
        },
        "latest": latest_cache,
        "records": records,
    }


HTML_PAGE = r"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Auto-Watering Telemetry · Grafana Style</title>
<style>
  :root {
    --bg: #111217;
    --panel: #181b1f;
    --panel-hover: #1e2228;
    --border: #2a2e35;
    --text: #d8d9da;
    --muted: #8e9299;
    --green: #73bf69;
    --blue: #5794f2;
    --amber: #ff9830;
    --red: #f2495c;
    --purple: #b877d9;
    --cyan: #56c3d6;
    --font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  }
  * { box-sizing: border-box; margin: 0; padding: 0; }
  body {
    background: var(--bg);
    color: var(--text);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "PingFang SC", sans-serif;
    font-size: 13px;
    line-height: 1.45;
  }
  .topbar {
    position: sticky; top: 0; z-index: 30;
    background: #14161b;
    border-bottom: 1px solid var(--border);
    padding: 10px 18px;
    display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px;
  }
  .brand { display: flex; align-items: center; gap: 10px; }
  @media (max-width: 640px) {
    .topbar { position: static; padding: 10px 12px; }
    .wrap { padding: 10px 12px 72px; }
  }
  .brand-dot {
    width: 10px; height: 10px; border-radius: 50%;
    background: var(--green); box-shadow: 0 0 8px var(--green);
  }
  .brand-dot.warn { background: var(--red); box-shadow: 0 0 8px var(--red); }
  .brand h1 { font-size: 15px; font-weight: 600; letter-spacing: .2px; }
  .brand .sub { color: var(--muted); font-size: 12px; }
  .controls { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .btn-group { display: inline-flex; background: var(--panel); border: 1px solid var(--border); border-radius: 4px; overflow: hidden; }
  .btn {
    background: transparent; color: var(--text); border: none;
    padding: 5px 10px; font-size: 12px; cursor: pointer; transition: background .15s;
  }
  .btn:hover { background: #262a31; }
  .btn.active { background: #2b4c7e; color: #fff; font-weight: 600; }
  .btn-solo {
    background: var(--panel); color: var(--text); border: 1px solid var(--border);
    border-radius: 4px; padding: 5px 10px; font-size: 12px; cursor: pointer; text-decoration: none;
  }
  .btn-solo:hover { background: #262a31; }
  .btn-solo.on { border-color: var(--green); color: var(--green); }

  .wrap { max-width: 1480px; margin: 0 auto; padding: 14px 18px 40px; }

  .alert-banner {
    background: rgba(242, 73, 92, 0.12);
    border: 1px solid rgba(242, 73, 92, 0.45);
    color: #ff8e99;
    border-radius: 4px; padding: 9px 14px; margin-bottom: 12px;
    display: none; align-items: center; gap: 10px; font-size: 13px;
  }
  .alert-banner.show { display: flex; }

  .kpi-grid {
    display: grid;
    grid-template-columns: repeat(6, minmax(0, 1fr));
    gap: 10px;
    margin-bottom: 12px;
  }
  @media (max-width: 1180px) { .kpi-grid { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
  @media (max-width: 640px)  { .kpi-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); } }

  .card {
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 12px 14px;
    position: relative;
  }
  .card-title {
    color: var(--muted); font-size: 11.5px; font-weight: 500;
    display: flex; justify-content: space-between; align-items: center;
    margin-bottom: 6px;
  }
  .kpi-val {
    font-family: var(--font-mono);
    font-size: 24px; font-weight: 700; line-height: 1.15;
    letter-spacing: -0.5px;
  }
  .kpi-sub { color: var(--muted); font-size: 11.5px; margin-top: 5px; font-family: var(--font-mono); }

  .pill {
    display: inline-block; padding: 1px 6px; border-radius: 3px;
    font-size: 11px; font-weight: 600; font-family: var(--font-mono);
  }
  .pill-green  { background: rgba(115,191,105,.18); color: var(--green); }
  .pill-blue   { background: rgba(87,148,242,.18);  color: var(--blue); }
  .pill-amber  { background: rgba(255,152,48,.18);  color: var(--amber); }
  .pill-red    { background: rgba(242,73,92,.18);   color: var(--red); }
  .pill-muted  { background: rgba(142,146,153,.16); color: var(--muted); }

  .charts-grid {
    display: grid;
    grid-template-columns: 1fr;
    gap: 12px;
    margin-bottom: 12px;
  }
  .charts-two {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
  }
  @media (max-width: 960px) { .charts-two { grid-template-columns: 1fr; } }

  .panel-header {
    display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center;
    gap: 8px; margin-bottom: 8px;
  }
  .panel-title { font-size: 13.5px; font-weight: 600; }
  .legend { display: flex; flex-wrap: wrap; gap: 12px; font-size: 11.5px; color: var(--muted); }
  .legend span { display: inline-flex; align-items: center; gap: 5px; }
  .swatch { width: 10px; height: 3px; border-radius: 1px; display: inline-block; }

  .chart-box { position: relative; width: 100%; height: 240px; }
  .chart-box.tall { height: 270px; }
  canvas { display: block; width: 100%; height: 100%; cursor: crosshair; touch-action: pan-y; }
  .sel-box {
    position: absolute; top: 14px; bottom: 26px; pointer-events: none;
    background: rgba(87, 148, 242, 0.22); border-left: 1px solid #5794f2; border-right: 1px solid #5794f2;
    display: none;
  }
  .timebar {
    background: #14161b; border: 1px solid var(--border); border-radius: 4px;
    padding: 8px 12px; margin-bottom: 12px;
    display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px;
  }
  .timebar-group { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .dt-input {
    background: #111217; border: 1px solid var(--border); color: var(--text);
    border-radius: 4px; padding: 4px 7px; font-size: 12px; font-family: var(--font-mono);
    color-scheme: dark;
  }
  .hint-txt { color: var(--muted); font-size: 11.5px; }

  .tooltip {
    position: fixed; z-index: 99; pointer-events: none;
    background: rgba(20, 22, 27, 0.96);
    border: 1px solid #3c424d; border-radius: 4px;
    padding: 8px 10px; font-size: 11.5px; font-family: var(--font-mono);
    box-shadow: 0 6px 20px rgba(0,0,0,.55);
    display: none; min-width: 195px;
  }
  .tooltip .tt-ts { color: #fff; font-weight: 600; margin-bottom: 4px; border-bottom: 1px solid #2e333c; padding-bottom: 3px; }
  .tooltip .tt-row { display: flex; justify-content: space-between; gap: 12px; margin: 2px 0; }

  .table-controls { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin-bottom: 8px; }
  .input {
    background: #111217; border: 1px solid var(--border); color: var(--text);
    border-radius: 4px; padding: 5px 9px; font-size: 12px; outline: none;
  }
  .input:focus { border-color: var(--blue); }
  .table-wrap { overflow-x: auto; max-height: 380px; overflow-y: auto; border: 1px solid var(--border); border-radius: 3px; }
  table { width: 100%; border-collapse: collapse; font-family: var(--font-mono); font-size: 12px; }
  thead th {
    position: sticky; top: 0; background: #14161b; color: var(--muted);
    text-align: left; padding: 7px 10px; border-bottom: 1px solid var(--border); font-weight: 600;
  }
  tbody td { padding: 6px 10px; border-bottom: 1px solid #22252b; white-space: nowrap; }
  tbody tr:hover { background: #1f232a; }
</style>
</head>
<body>

<div class="topbar">
  <div class="brand">
    <div id="healthDot" class="brand-dot"></div>
    <div>
      <h1>Auto-Watering Telemetry</h1>
      <div class="sub" id="subStatus">加载中...</div>
    </div>
  </div>
  <div class="controls">
    <div class="btn-group" id="rangeBtns">
      <button class="btn" data-r="1h">1h</button>
      <button class="btn" data-r="6h">6h</button>
      <button class="btn active" data-r="24h">24h</button>
      <button class="btn" data-r="3d">3 天</button>
      <button class="btn" data-r="7d">7 天</button>
      <button class="btn" data-r="all">全部</button>
    </div>
    <button id="autoBtn" class="btn-solo on">自动刷新 30s</button>
    <button id="refreshBtn" class="btn-solo">立即刷新</button>
    <a class="btn-solo" href="/api/export.csv">导出 CSV</a>
    <a class="btn-solo" href="http://192.168.31.250:8080/" target="_blank">设备主页 ↗</a>
  </div>
</div>

<div class="wrap">
  <div id="alertBanner" class="alert-banner"></div>

  <div class="timebar">
    <div class="timebar-group">
      <div class="btn-group">
        <button class="btn" id="panLeftBtn" title="时间轴左移">◀ 前移</button>
        <button class="btn" id="zoomOutBtn" title="时间范围扩大 2 倍">− 缩小</button>
        <button class="btn" id="panRightBtn" title="时间轴右移">后移 ▶</button>
        <button class="btn" id="resetZoomBtn" title="回到当前实时窗口">重置</button>
      </div>
      <span class="hint-txt">电脑：图上拖选放大 / 双击重置 ｜ 手机：图上左右滑平移</span>
    </div>
    <div class="timebar-group">
      <input type="datetime-local" id="fromInput" class="dt-input">
      <span style="color:var(--muted)">~</span>
      <input type="datetime-local" id="toInput" class="dt-input">
      <button id="applyTimeBtn" class="btn-solo">应用时段</button>
    </div>
  </div>

  <div class="kpi-grid">
    <div class="card">
      <div class="card-title"><span>运行健康</span><span id="kHealthPill" class="pill pill-green">OK</span></div>
      <div class="kpi-val" id="kHealthVal">—</div>
      <div class="kpi-sub" id="kHealthSub">—</div>
    </div>
    <div class="card">
      <div class="card-title"><span>电池电压 / 电量</span><span id="kChgPill" class="pill pill-muted">—</span></div>
      <div class="kpi-val" id="kBatVal">—</div>
      <div class="kpi-sub" id="kBatSub">—</div>
    </div>
    <div class="card">
      <div class="card-title"><span>土壤湿度</span><span id="kProbePill" class="pill pill-muted">—</span></div>
      <div class="kpi-val" id="kMoistVal">—</div>
      <div class="kpi-sub" id="kMoistSub">—</div>
    </div>
    <div class="card">
      <div class="card-title"><span>水位 & 今日浇水</span><span id="kLevelPill" class="pill pill-muted">—</span></div>
      <div class="kpi-val" id="kWaterVal">—</div>
      <div class="kpi-sub" id="kWaterSub">—</div>
    </div>
    <div class="card">
      <div class="card-title"><span>阳台 Wi-Fi 信号</span><span id="kWifiPill" class="pill pill-muted">—</span></div>
      <div class="kpi-val" id="kWifiVal">—</div>
      <div class="kpi-sub" id="kWifiSub">—</div>
    </div>
    <div class="card">
      <div class="card-title"><span>窗口统计</span><span id="kVerPill" class="pill pill-blue">—</span></div>
      <div class="kpi-val" id="kWakeVal">—</div>
      <div class="kpi-sub" id="kWakeSub">—</div>
    </div>
  </div>

  <div class="charts-grid">
    <div class="card">
      <div class="panel-header">
        <div class="panel-title">电池电压 (V) & 电量 (%) · 充放电趋势</div>
        <div class="legend">
          <label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer;color:var(--text)">
            <input type="checkbox" id="smoothBatChk" checked style="accent-color:#73bf69"> 稳态平滑(去锯齿)
          </label>
          <span><i class="swatch" style="background:#73bf69"></i>电压 (V)</span>
          <span><i class="swatch" style="background:#5794f2"></i>电量 (%)</span>
          <span><i class="swatch" style="background:rgba(115,191,105,.35);height:8px"></i>充电时段</span>
          <span><i class="swatch" style="background:#ff9830"></i>3.40V 禁泵</span>
          <span><i class="swatch" style="background:#f2495c"></i>3.25V 保护</span>
        </div>
      </div>
      <div class="chart-box tall"><canvas id="chartBat"></canvas><div class="sel-box" id="selBat"></div></div>
    </div>

    <div class="charts-two">
      <div class="card">
        <div class="panel-header">
          <div class="panel-title">土壤湿度 (%) & 原始 ADC</div>
          <div class="legend">
            <span><i class="swatch" style="background:#56c3d6"></i>湿度 (%)</span>
            <span><i class="swatch" style="background:#b877d9"></i>ADC 原始值</span>
            <span><i class="swatch" style="background:#5794f2;height:8px"></i>浇水事件</span>
          </div>
        </div>
        <div class="chart-box"><canvas id="chartMoist"></canvas><div class="sel-box" id="selMoist"></div></div>
      </div>

      <div class="card">
        <div class="panel-header">
          <div class="panel-title">Wi-Fi 信号 (dBm) & 唤醒健康</div>
          <div class="legend">
            <span><i class="swatch" style="background:#ff9830"></i>RSSI (dBm)</span>
            <span><i class="swatch" style="background:#73bf69;height:6px;width:6px;border-radius:50%"></i>正常深睡醒 (rst=8)</span>
            <span><i class="swatch" style="background:#f2495c;height:6px;width:6px;border-radius:50%"></i>非定时重启/离线</span>
          </div>
        </div>
        <div class="chart-box"><canvas id="chartWifi"></canvas><div class="sel-box" id="selWifi"></div></div>
      </div>
    </div>
  </div>

  <div class="card">
    <div class="panel-header">
      <div class="panel-title">历史遥测日志（最新在上）</div>
      <div class="table-controls">
        <select id="filterReason" class="input">
          <option value="all">全部事件</option>
          <option value="wakeup">深睡唤醒 (wakeup)</option>
          <option value="before_sleep">入睡前 (before_sleep)</option>
          <option value="backfill">断网补报 (backfill)</option>
          <option value="watered">浇水事件</option>
          <option value="alert">异常 / 离线</option>
        </select>
        <input id="searchBox" class="input" placeholder="搜索备注 / rst / 状态..." style="width:190px">
        <span id="tableCount" style="color:var(--muted);font-size:12px"></span>
      </div>
    </div>
    <div class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>时间</th>
            <th>事件</th>
            <th>电压 / 电量</th>
            <th>充放电</th>
            <th>土壤湿度 (raw)</th>
            <th>水位</th>
            <th>泵 / 次数</th>
            <th>RSSI</th>
            <th>唤醒原因 & 状态</th>
          </tr>
        </thead>
        <tbody id="logBody"></tbody>
      </table>
    </div>
  </div>
</div>

<div id="tooltip" class="tooltip"></div>

<script>
let currentRange = "24h";
let customFrom = null;
let customTo = null;
let autoRefresh = true;
let timerId = null;
let lastPayload = null;
const chartMeta = {};

function toLocalInputVal(epoch) {
  const d = new Date(epoch * 1000);
  const p = n => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth()+1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
}

function fmtTime(epoch, shortDate = false) {
  const d = new Date(epoch * 1000);
  const p = n => String(n).padStart(2, "0");
  const hm = `${p(d.getHours())}:${p(d.getMinutes())}`;
  if (shortDate) return `${p(d.getMonth()+1)}-${p(d.getDate())} ${hm}`;
  return `${d.getFullYear()}-${p(d.getMonth()+1)}-${p(d.getDate())} ${hm}:${p(d.getSeconds())}`;
}

function fmtDur(s) {
  if (s == null) return "—";
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s/60)}m ${s%60}s`;
  return `${Math.floor(s/3600)}h ${Math.floor((s%3600)/60)}m`;
}

async function loadData() {
  let url = `/api/data?range=${encodeURIComponent(currentRange)}`;
  if (customFrom != null && customTo != null && customTo > customFrom) {
    url = `/api/data?range=custom&from=${encodeURIComponent(customFrom)}&to=${encodeURIComponent(customTo)}`;
  }
  const res = await fetch(url);
  const data = await res.json();
  lastPayload = data;
  if (data.window) {
    document.getElementById("fromInput").value = toLocalInputVal(data.window.start);
    document.getElementById("toInput").value = toLocalInputVal(data.window.end);
  }
  renderAll(data);
}

function getAxisBounds(pts) {
  if (customFrom != null && customTo != null && customTo > customFrom) {
    return [customFrom, customTo];
  }
  const xMin = pts[0].epoch;
  const xMax = Math.max(pts[pts.length - 1].epoch, xMin + 60);
  return [xMin, xMax];
}

function renderAll(data) {
  const latest = (data.latest && data.latest.data) || {};
  const bat = latest.battery || {};
  const slp = latest.sleep || {};
  const h = data.health || {};
  const sum = data.summary || {};

  // Topbar + Alert banner
  const dot = document.getElementById("healthDot");
  dot.className = "brand-dot" + (h.ok ? "" : " warn");
  document.getElementById("subStatus").textContent =
    `总历史 ${data.total_all_records} 条 · 当前窗口 ${data.count} 条 · 上次上报 ${h.age_s != null ? fmtDur(h.age_s) + "前" : "未知"}`;

  const banner = document.getElementById("alertBanner");
  if (!h.ok && h.alerts && h.alerts.length) {
    banner.textContent = "⚠ 运行告警：" + h.alerts.join(" ｜ ");
    banner.classList.add("show");
  } else {
    banner.classList.remove("show");
  }

  // KPI 1: Health
  const hp = document.getElementById("kHealthPill");
  hp.textContent = h.ok ? "健康" : "告警";
  hp.className = "pill " + (h.ok ? "pill-green" : "pill-red");
  document.getElementById("kHealthVal").style.color = h.ok ? "var(--green)" : "var(--red)";
  document.getElementById("kHealthVal").textContent = h.ok ? "正常" : `${h.alerts.length} 项异常`;
  document.getElementById("kHealthSub").textContent =
    h.next_wake_in_s != null ? `深睡中 · 下次唤醒约 ${fmtDur(h.next_wake_in_s)}` :
    (latest.state ? `状态: ${latest.state}` : "—");

  // KPI 2: Battery
  const bv = bat.voltage;
  const bp = bat.percent;
  document.getElementById("kBatVal").textContent = bv != null ? `${bv.toFixed(2)}V` : "—";
  document.getElementById("kBatVal").style.color =
    bv == null ? "var(--text)" : bv < 3.4 ? "var(--red)" : bv < 3.65 ? "var(--amber)" : "var(--green)";
  const cp = document.getElementById("kChgPill");
  const cs = bat.charge_state || "—";
  cp.textContent = cs === "Charging" ? "充电中" : cs === "Full" ? "已充满" : cs === "Discharging" ? "放电中" : cs;
  cp.className = "pill " + (cs === "Charging" ? "pill-blue" : cs === "Full" ? "pill-green" : "pill-muted");
  const rateTxt = sum.v_rate_mv_h != null ? `${sum.v_rate_mv_h > 0 ? "+" : ""}${sum.v_rate_mv_h} mV/h` : "—";
  document.getElementById("kBatSub").textContent =
    `${bp != null ? bp + "%" : "—"} · 趋势 ${rateTxt} · 源 ${bat.src || "—"}`;

  // KPI 3: Moisture
  const mp = latest.moisture != null ? (latest.moisture * 100).toFixed(1) : null;
  document.getElementById("kMoistVal").textContent = mp != null ? `${mp}%` : "—";
  document.getElementById("kMoistVal").style.color = "var(--cyan)";
  const pp = document.getElementById("kProbePill");
  pp.textContent = latest.probe_ok === false ? "探头异常" : latest.probe_ok === true ? "探头正常" : "—";
  pp.className = "pill " + (latest.probe_ok === false ? "pill-red" : "pill-green");
  document.getElementById("kMoistSub").textContent =
    `ADC raw: ${latest.moisture_raw ?? "—"} · 干${(latest.soil_cal||{}).raw_dry ?? 3100}/湿${(latest.soil_cal||{}).raw_wet ?? 1800}`;

  // KPI 4: Water
  const lvl = latest.level || "—";
  const lp = document.getElementById("kLevelPill");
  lp.textContent = lvl === "Normal" ? "水位正常" : lvl;
  lp.className = "pill " + (lvl === "Normal" ? "pill-green" : "pill-red");
  document.getElementById("kWaterVal").textContent = `${latest.daily_count ?? 0} / ${latest.daily_limit ?? 5}`;
  document.getElementById("kWaterSub").textContent =
    `水泵: ${latest.pump_on ? "运行中" : "关闭"} · 窗口浇水 ${sum.watering_events ?? 0} 次`;

  // KPI 5: Wi-Fi
  const rssi = latest.rssi;
  document.getElementById("kWifiVal").textContent = rssi != null ? `${rssi} dBm` : "—";
  document.getElementById("kWifiVal").style.color =
    rssi == null ? "var(--text)" : rssi >= -67 ? "var(--green)" : rssi >= -78 ? "var(--amber)" : "var(--red)";
  const wp = document.getElementById("kWifiPill");
  wp.textContent = rssi == null ? "—" : rssi >= -67 ? "极佳" : rssi >= -78 ? "良好" : "偏弱";
  wp.className = "pill " + (rssi == null ? "pill-muted" : rssi >= -67 ? "pill-green" : rssi >= -78 ? "pill-amber" : "pill-red");
  document.getElementById("kWifiSub").textContent = `IP ${latest.ip || "—"} · ${latest.reset_reason || "—"}`;

  // KPI 6: Window stats
  document.getElementById("kVerPill").textContent = latest.version ? `v${latest.version}` : "—";
  document.getElementById("kWakeVal").textContent = `${sum.wake_count ?? 0} 次唤醒`;
  document.getElementById("kWakeSub").textContent =
    `异常重启 ${sum.abnormal_reboots ?? 0} · 电压 ${sum.v_min != null ? sum.v_min.toFixed(2) : "—"}~${sum.v_max != null ? sum.v_max.toFixed(2) : "—"}V`;

  renderBatteryChart(data.records);
  renderMoistureChart(data.records);
  renderWifiChart(data.records);
  renderTable(data.records);
}

function setupCanvas(id) {
  const canvas = document.getElementById(id);
  const dpr = window.devicePixelRatio || 1;
  const rect = canvas.getBoundingClientRect();
  canvas.width = Math.max(10, Math.floor(rect.width * dpr));
  canvas.height = Math.max(10, Math.floor(rect.height * dpr));
  const ctx = canvas.getContext("2d");
  ctx.scale(dpr, dpr);
  return { canvas, ctx, w: rect.width, h: rect.height };
}

function drawGrid(ctx, pad, pw, ph, xMin, xMax, yTicks, fmtY, yTicksR, fmtYR) {
  ctx.strokeStyle = "#252931";
  ctx.lineWidth = 1;
  ctx.font = "11px ui-monospace, Menlo, monospace";
  ctx.fillStyle = "#8e9299";

  // Horizontal grid + Y labels
  yTicks.forEach((v, i) => {
    const y = pad.t + ph - (i / (yTicks.length - 1)) * ph;
    ctx.beginPath(); ctx.moveTo(pad.l, y); ctx.lineTo(pad.l + pw, y); ctx.stroke();
    ctx.textAlign = "right";
    ctx.fillText(fmtY(v), pad.l - 6, y + 3.5);
  });
  if (yTicksR && fmtYR) {
    ctx.fillStyle = "#6c8ebf";
    yTicksR.forEach((v, i) => {
      const y = pad.t + ph - (i / (yTicksR.length - 1)) * ph;
      ctx.textAlign = "left";
      ctx.fillText(fmtYR(v), pad.l + pw + 6, y + 3.5);
    });
  }

  // Vertical time ticks
  const nX = Math.max(2, Math.min(6, Math.floor(pw / 95)));
  ctx.fillStyle = "#8e9299";
  ctx.textAlign = "center";
  const span = Math.max(60, xMax - xMin);
  const showDate = span > 18 * 3600;
  for (let i = 0; i <= nX; i++) {
    const t = xMin + (span * i) / nX;
    const x = pad.l + (pw * i) / nX;
    ctx.beginPath(); ctx.moveTo(x, pad.t); ctx.lineTo(x, pad.t + ph); ctx.stroke();
    const d = new Date(t * 1000);
    const p = n => String(n).padStart(2, "0");
    const lbl = showDate ? `${p(d.getMonth()+1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}` : `${p(d.getHours())}:${p(d.getMinutes())}`;
    ctx.fillText(lbl, x, pad.t + ph + 16);
  }
}

function drawEmpty(ctx, w, h, msg) {
  ctx.fillStyle = "#6e737d";
  ctx.font = "13px sans-serif";
  ctx.textAlign = "center";
  ctx.fillText(msg, w / 2, h / 2);
}

function renderBatteryChart(records) {
  const { canvas, ctx, w, h } = setupCanvas("chartBat");
  let pts = records.filter(r => r.battery_v != null && r.battery_v > 2.0);
  const smoothOn = document.getElementById("smoothBatChk") && document.getElementById("smoothBatChk").checked;
  if (smoothOn && pts.length > 2) {
    // 若同一次唤醒 60s 内已有入睡前稳态点 (before_sleep)，跳过开机第 4s Wi-Fi 峰值拉低点 (wakeup)
    pts = pts.filter((p, idx, arr) => {
      if (p.reason !== "wakeup") return true;
      const next = arr[idx + 1];
      return !(next && next.reason === "before_sleep" && Math.abs(next.epoch - p.epoch) <= 90);
    });
  }
  if (!pts.length) { drawEmpty(ctx, w, h, "当前时间范围暂无电池数据"); return; }

  const pad = { t: 14, r: 44, b: 26, l: 48 };
  const pw = w - pad.l - pad.r, ph = h - pad.t - pad.b;
  const [xMin, xMax] = getAxisBounds(pts);
  const yMin = 3.15, yMax = 4.25;
  const toX = t => pad.l + ((t - xMin) / (xMax - xMin)) * pw;
  const toY = v => pad.t + ph - ((Math.min(yMax, Math.max(yMin, v)) - yMin) / (yMax - yMin)) * ph;
  const toYPct = p => pad.t + ph - (Math.min(100, Math.max(0, p)) / 100) * ph;

  // Shade Charging/Full intervals
  for (let i = 0; i < pts.length; i++) {
    if (pts[i].charge_state === "Charging" || pts[i].charge_state === "Full") {
      const x1 = toX(pts[i].epoch);
      const x2 = i + 1 < pts.length ? Math.min(toX(pts[i+1].epoch), x1 + 36) : x1 + 8;
      ctx.fillStyle = pts[i].charge_state === "Full" ? "rgba(115,191,105,0.16)" : "rgba(87,148,242,0.12)";
      ctx.fillRect(x1 - 3, pad.t, Math.max(6, x2 - x1 + 3), ph);
    }
  }

  drawGrid(ctx, pad, pw, ph, xMin, xMax, [3.15, 3.425, 3.70, 3.975, 4.25], v => v.toFixed(2)+"V", [0, 25, 50, 75, 100], p => p+"%");

  // Threshold lines
  [[4.15, "#73bf69"], [3.40, "#ff9830"], [3.25, "#f2495c"]].forEach(([tv, col]) => {
    const y = toY(tv);
    ctx.save();
    ctx.strokeStyle = col; ctx.globalAlpha = 0.55; ctx.setLineDash([4, 4]); ctx.lineWidth = 1;
    ctx.beginPath(); ctx.moveTo(pad.l, y); ctx.lineTo(pad.l + pw, y); ctx.stroke();
    ctx.restore();
  });

  // Percent line (blue)
  ctx.strokeStyle = "#5794f2"; ctx.lineWidth = 1.6;
  ctx.beginPath();
  pts.forEach((p, i) => {
    if (p.battery_pct == null) return;
    const x = toX(p.epoch), y = toYPct(p.battery_pct);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  // Voltage area + line (green)
  ctx.beginPath();
  pts.forEach((p, i) => {
    const x = toX(p.epoch), y = toY(p.battery_v);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.strokeStyle = "#73bf69"; ctx.lineWidth = 2.2; ctx.stroke();

  ctx.lineTo(toX(pts[pts.length-1].epoch), pad.t + ph);
  ctx.lineTo(toX(pts[0].epoch), pad.t + ph);
  ctx.closePath();
  const grad = ctx.createLinearGradient(0, pad.t, 0, pad.t + ph);
  grad.addColorStop(0, "rgba(115,191,105,0.22)");
  grad.addColorStop(1, "rgba(115,191,105,0.01)");
  ctx.fillStyle = grad; ctx.fill();

  // Points
  ctx.fillStyle = "#73bf69";
  if (pts.length <= 140) {
    pts.forEach(p => {
      ctx.beginPath(); ctx.arc(toX(p.epoch), toY(p.battery_v), 2.3, 0, Math.PI*2); ctx.fill();
    });
  }

  chartMeta["chartBat"] = { pad, pw, ph, xMin, xMax, pts, kind: "bat" };
}

function renderMoistureChart(records) {
  const { canvas, ctx, w, h } = setupCanvas("chartMoist");
  const pts = records.filter(r => r.moisture_pct != null);
  if (!pts.length) { drawEmpty(ctx, w, h, "当前时间范围暂无湿度数据"); return; }

  const pad = { t: 14, r: 44, b: 26, l: 46 };
  const pw = w - pad.l - pad.r, ph = h - pad.t - pad.b;
  const [xMin, xMax] = getAxisBounds(pts);
  const toX = t => pad.l + ((t - xMin) / (xMax - xMin)) * pw;
  const toY = v => pad.t + ph - (Math.min(100, Math.max(0, v)) / 100) * ph;
  const toYRaw = v => pad.t + ph - (Math.min(4000, Math.max(0, v)) / 4000) * ph;

  drawGrid(ctx, pad, pw, ph, xMin, xMax, [0, 25, 50, 75, 100], v => v+"%", [0, 1000, 2000, 3000, 4000], v => v);

  // Watering annotations
  pts.forEach(p => {
    if (p.pump_on === 1 || p.reason === "watered") {
      const x = toX(p.epoch);
      ctx.save(); ctx.strokeStyle = "#5794f2"; ctx.lineWidth = 1.5; ctx.setLineDash([3, 3]);
      ctx.beginPath(); ctx.moveTo(x, pad.t); ctx.lineTo(x, pad.t + ph); ctx.stroke();
      ctx.restore();
    }
  });

  // Raw ADC (purple)
  ctx.strokeStyle = "rgba(184,119,217,0.75)"; ctx.lineWidth = 1.4;
  ctx.beginPath();
  pts.forEach((p, i) => {
    if (p.moisture_raw == null) return;
    const x = toX(p.epoch), y = toYRaw(p.moisture_raw);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  // Moisture % (cyan)
  ctx.strokeStyle = "#56c3d6"; ctx.lineWidth = 2.1;
  ctx.beginPath();
  pts.forEach((p, i) => {
    const x = toX(p.epoch), y = toY(p.moisture_pct);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  chartMeta["chartMoist"] = { pad, pw, ph, xMin, xMax, pts, kind: "moist" };
}

function renderWifiChart(records) {
  const { canvas, ctx, w, h } = setupCanvas("chartWifi");
  const pts = records.filter(r => r.rssi_dbm != null);
  if (!pts.length) { drawEmpty(ctx, w, h, "当前时间范围暂无信号数据"); return; }

  const pad = { t: 14, r: 18, b: 26, l: 48 };
  const pw = w - pad.l - pad.r, ph = h - pad.t - pad.b;
  const [xMin, xMax] = getAxisBounds(pts);
  const yMin = -95, yMax = -15;
  const toX = t => pad.l + ((t - xMin) / (xMax - xMin)) * pw;
  const toY = v => pad.t + ph - ((Math.min(yMax, Math.max(yMin, v)) - yMin) / (yMax - yMin)) * ph;

  drawGrid(ctx, pad, pw, ph, xMin, xMax, [-95, -75, -55, -35, -15], v => v+"");

  // -80 dBm alert line
  const yWarn = toY(-80);
  ctx.save(); ctx.strokeStyle = "#f2495c"; ctx.globalAlpha = 0.5; ctx.setLineDash([4, 4]);
  ctx.beginPath(); ctx.moveTo(pad.l, yWarn); ctx.lineTo(pad.l + pw, yWarn); ctx.stroke();
  ctx.restore();

  ctx.strokeStyle = "#ff9830"; ctx.lineWidth = 1.8;
  ctx.beginPath();
  pts.forEach((p, i) => {
    const x = toX(p.epoch), y = toY(p.rssi_dbm);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  pts.forEach(p => {
    const x = toX(p.epoch), y = toY(p.rssi_dbm);
    const rr = p.reset_reason || "";
    const isSleepWake = rr.includes("rst=8");
    const isAbnormal = rr && !isSleepWake && !rr.includes("rst=3");
    if (isSleepWake || isAbnormal || pts.length <= 80) {
      ctx.fillStyle = isSleepWake ? "#73bf69" : isAbnormal ? "#f2495c" : "#ff9830";
      ctx.beginPath(); ctx.arc(x, y, isSleepWake || isAbnormal ? 3 : 2, 0, Math.PI*2); ctx.fill();
    }
  });

  chartMeta["chartWifi"] = { pad, pw, ph, xMin, xMax, pts, kind: "wifi" };
}

function renderTable(records) {
  const f = document.getElementById("filterReason").value;
  const q = document.getElementById("searchBox").value.trim().toLowerCase();
  const rev = [...records].reverse().filter(r => {
    if (f === "wakeup" && r.reason !== "wakeup") return false;
    if (f === "before_sleep" && r.reason !== "before_sleep") return false;
    if (f === "backfill" && r.reason !== "backfill") return false;
    if (f === "watered" && !(r.reason === "watered" || r.reason === "watering" || r.reason === "soak" || r.pump_on === 1)) return false;
    if (f === "alert" && !(r.online === 0 || (r.battery_v != null && r.battery_v < 3.4) || r.probe_ok === false)) return false;
    if (q) {
      const hay = `${r.ts} ${r.reason} ${r.state} ${r.reset_reason} ${r.charge_state} ${r.note}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  document.getElementById("tableCount").textContent = `显示 ${Math.min(rev.length, 200)} / ${rev.length} 条`;
  const tbody = document.getElementById("logBody");
  tbody.innerHTML = rev.slice(0, 200).map(r => {
    const batTxt = r.battery_v != null ? `${r.battery_v.toFixed(3)}V (${r.battery_pct ?? "—"}%)` : "—";
    const chgCls = r.charge_state === "Charging" ? "pill-blue" : r.charge_state === "Full" ? "pill-green" : "pill-muted";
    const chgTxt = r.charge_state || "—";
    const evCls = r.online === 0 ? "pill-red" : r.reason === "backfill" ? "pill-amber" : r.reason === "wakeup" ? "pill-green" : (r.reason === "watered" || r.reason === "watering" || r.reason === "soak") ? "pill-blue" : "pill-muted";
    const moistTxt = r.moisture_pct != null ? `${r.moisture_pct.toFixed(1)}% (${r.moisture_raw ?? "—"})` : "—";
    return `<tr>
      <td>${fmtTime(r.epoch)}</td>
      <td><span class="pill ${evCls}">${r.reason || (r.online ? "ok" : "offline")}</span></td>
      <td>${batTxt}</td>
      <td><span class="pill ${chgCls}">${chgTxt}</span></td>
      <td>${moistTxt}</td>
      <td>${r.water_level || "—"}</td>
      <td>${r.pump_on ? "开" : "关"} / ${r.daily_count ?? "—"}</td>
      <td>${r.rssi_dbm != null ? r.rssi_dbm + " dBm" : "—"}</td>
      <td style="color:var(--muted)">${r.reset_reason ? r.reset_reason + " · " : ""}${r.state || r.note || ""}</td>
    </tr>`;
  }).join("");
}

// Hover & Touch tooltips across all 3 charts (auto-hide on scroll / tap outside / clamp to viewport)
const tt = document.getElementById("tooltip");
let ttTimer = null;
function hideTooltip() {
  tt.style.display = "none";
  if (ttTimer) { clearTimeout(ttTimer); ttTimer = null; }
}
function showTooltipAt(id, clientX, clientY, isTouch) {
  const el = document.getElementById(id);
  const m = chartMeta[id];
  if (!m || !m.pts.length) { hideTooltip(); return; }
  const rect = el.getBoundingClientRect();
  const mx = clientX - rect.left;
  if (mx < m.pad.l || mx > m.pad.l + m.pw) { hideTooltip(); return; }
  const targetT = m.xMin + ((mx - m.pad.l) / m.pw) * (m.xMax - m.xMin);
  let best = m.pts[0], bestD = Math.abs(best.epoch - targetT);
  for (const p of m.pts) {
    const d = Math.abs(p.epoch - targetT);
    if (d < bestD) { best = p; bestD = d; }
  }
  let rows = "";
  if (best.battery_v != null) rows += `<div class="tt-row"><span style="color:#73bf69">电池电压</span><span>${best.battery_v.toFixed(3)} V (${best.battery_pct ?? "—"}%)</span></div>`;
  if (best.charge_state) rows += `<div class="tt-row"><span style="color:#5794f2">充放电</span><span>${best.charge_state}</span></div>`;
  if (best.moisture_pct != null) rows += `<div class="tt-row"><span style="color:#56c3d6">土壤湿度</span><span>${best.moisture_pct.toFixed(1)}% (raw ${best.moisture_raw ?? "—"})</span></div>`;
  if (best.rssi_dbm != null) rows += `<div class="tt-row"><span style="color:#ff9830">Wi-Fi</span><span>${best.rssi_dbm} dBm</span></div>`;
  if (best.reset_reason) rows += `<div class="tt-row"><span style="color:#8e9299">唤醒</span><span>${best.reset_reason}</span></div>`;
  if (best.state) rows += `<div class="tt-row"><span style="color:#8e9299">状态</span><span>${best.state}</span></div>`;

  tt.innerHTML = `<div class="tt-ts">${fmtTime(best.epoch)}</div>${rows}`;
  tt.style.display = "block";
  const ttW = tt.offsetWidth || 215;
  const ttH = tt.offsetHeight || 130;
  let tx = clientX + 14;
  if (tx + ttW > window.innerWidth - 8) tx = clientX - ttW - 14;
  tx = Math.max(8, Math.min(window.innerWidth - ttW - 8, tx));
  let ty = clientY + (isTouch ? -ttH - 18 : 14);
  if (ty < 8) ty = clientY + 18;
  ty = Math.max(8, Math.min(window.innerHeight - ttH - 8, ty));
  tt.style.left = tx + "px";
  tt.style.top = ty + "px";
  if (isTouch) {
    if (ttTimer) clearTimeout(ttTimer);
    ttTimer = setTimeout(hideTooltip, 2800);
  }
}

function setCustomWindow(f, t) {
  if (t - f < 120) return;
  customFrom = f;
  customTo = t;
  document.querySelectorAll("#rangeBtns .btn").forEach(b => b.classList.remove("active"));
  loadData();
}

function panWindow(fraction) {
  const m = chartMeta["chartBat"] || chartMeta["chartMoist"] || chartMeta["chartWifi"];
  const w = lastPayload && lastPayload.window;
  const s = m ? m.xMin : (w ? w.start : Date.now()/1000 - 3600);
  const e = m ? m.xMax : (w ? w.end : Date.now()/1000);
  const span = Math.max(300, e - s);
  const shift = span * fraction;
  setCustomWindow(s + shift, e + shift);
}

function zoomOutWindow() {
  const m = chartMeta["chartBat"] || chartMeta["chartMoist"] || chartMeta["chartWifi"];
  const w = lastPayload && lastPayload.window;
  const s = m ? m.xMin : (w ? w.start : Date.now()/1000 - 3600);
  const e = m ? m.xMax : (w ? w.end : Date.now()/1000);
  const mid = (s + e) / 2;
  const half = Math.max(300, (e - s));
  setCustomWindow(mid - half, mid + half);
}

function resetZoom() {
  customFrom = null;
  customTo = null;
  document.querySelectorAll("#rangeBtns .btn").forEach(b => {
    b.classList.toggle("active", b.dataset.r === currentRange);
  });
  loadData();
}

// Mouse drag-to-zoom + Shift-drag pan + Touch swipe pan across all 3 charts
const chartPairs = [["chartBat", "selBat"], ["chartMoist", "selMoist"], ["chartWifi", "selWifi"]];
chartPairs.forEach(([id, selId]) => {
  const el = document.getElementById(id);
  const sel = document.getElementById(selId);
  let drag = null;

  el.addEventListener("pointerdown", e => {
    const m = chartMeta[id];
    if (!m || !m.pts.length) return;
    if (e.pointerType === "mouse" && e.button !== 0) return;
    const rect = el.getBoundingClientRect();
    const x = e.clientX - rect.left;
    if (x < m.pad.l || x > m.pad.l + m.pw) return;
    drag = {
      pointerId: e.pointerId,
      isTouch: e.pointerType !== "mouse",
      panMode: e.pointerType !== "mouse" || e.shiftKey,
      startX: e.clientX,
      startY: e.clientY,
      relStartX: x,
      xMin: m.xMin,
      xMax: m.xMax,
      moved: false,
      lockedHoriz: false,
    };
    if (!drag.isTouch) el.setPointerCapture(e.pointerId);
  });

  el.addEventListener("pointermove", e => {
    const m = chartMeta[id];
    if (drag && drag.pointerId === e.pointerId && m) {
      const dx = e.clientX - drag.startX;
      const dy = e.clientY - drag.startY;
      if (!drag.moved && Math.abs(dx) > 8) {
        if (!drag.isTouch || Math.abs(dx) > Math.abs(dy) * 1.2) {
          drag.moved = true;
          drag.lockedHoriz = true;
          hideTooltip();
        } else {
          drag = null; // 手机竖向滚屏，放行
          return;
        }
      }
      if (drag.moved && !drag.panMode) {
        const rect = el.getBoundingClientRect();
        const curX = Math.max(m.pad.l, Math.min(m.pad.l + m.pw, e.clientX - rect.left));
        const left = Math.min(drag.relStartX, curX);
        const width = Math.abs(curX - drag.relStartX);
        sel.style.left = left + "px";
        sel.style.width = width + "px";
        sel.style.display = "block";
      }
      return;
    }
    if (e.pointerType === "mouse") showTooltipAt(id, e.clientX, e.clientY, false);
  });

  function finishDrag(e) {
    if (!drag || drag.pointerId !== e.pointerId) return;
    const d = drag; drag = null;
    sel.style.display = "none";
    const m = chartMeta[id];
    if (!m) return;
    if (!d.moved) {
      if (d.isTouch) showTooltipAt(id, e.clientX, e.clientY, true);
      return;
    }
    const span = d.xMax - d.xMin;
    if (d.panMode) {
      const dx = e.clientX - d.startX;
      const shift = -(dx / m.pw) * span;
      setCustomWindow(d.xMin + shift, d.xMax + shift);
    } else {
      const rect = el.getBoundingClientRect();
      const endX = Math.max(m.pad.l, Math.min(m.pad.l + m.pw, e.clientX - rect.left));
      const x1 = Math.min(d.relStartX, endX);
      const x2 = Math.max(d.relStartX, endX);
      if (x2 - x1 >= 14) {
        const t1 = d.xMin + ((x1 - m.pad.l) / m.pw) * span;
        const t2 = d.xMin + ((x2 - m.pad.l) / m.pw) * span;
        setCustomWindow(t1, t2);
      }
    }
  }
  el.addEventListener("pointerup", finishDrag);
  el.addEventListener("pointercancel", () => { drag = null; sel.style.display = "none"; });
  el.addEventListener("dblclick", resetZoom);
  el.addEventListener("mouseleave", hideTooltip);
});
window.addEventListener("scroll", hideTooltip, { passive: true });
document.addEventListener("touchstart", e => {
  if (!e.target || e.target.tagName !== "CANVAS") hideTooltip();
}, { passive: true });

document.querySelectorAll("#rangeBtns .btn").forEach(btn => {
  btn.addEventListener("click", () => {
    document.querySelectorAll("#rangeBtns .btn").forEach(b => b.classList.remove("active"));
    btn.classList.add("active");
    currentRange = btn.dataset.r;
    customFrom = null;
    customTo = null;
    loadData();
  });
});

document.getElementById("panLeftBtn").addEventListener("click", () => panWindow(-0.4));
document.getElementById("panRightBtn").addEventListener("click", () => panWindow(0.4));
document.getElementById("zoomOutBtn").addEventListener("click", zoomOutWindow);
document.getElementById("resetZoomBtn").addEventListener("click", resetZoom);
document.getElementById("applyTimeBtn").addEventListener("click", () => {
  const f = Date.parse(document.getElementById("fromInput").value);
  const t = Date.parse(document.getElementById("toInput").value);
  if (!isNaN(f) && !isNaN(t) && t > f) setCustomWindow(f / 1000, t / 1000);
});

document.getElementById("refreshBtn").addEventListener("click", loadData);
document.getElementById("autoBtn").addEventListener("click", e => {
  autoRefresh = !autoRefresh;
  e.target.classList.toggle("on", autoRefresh);
  e.target.textContent = autoRefresh ? "自动刷新 30s" : "自动刷新 关";
  resetTimer();
});
document.getElementById("filterReason").addEventListener("change", () => lastPayload && renderTable(lastPayload.records));
document.getElementById("searchBox").addEventListener("input", () => lastPayload && renderTable(lastPayload.records));
document.getElementById("smoothBatChk").addEventListener("change", () => lastPayload && renderBatteryChart(lastPayload.records));
window.addEventListener("resize", () => lastPayload && renderAll(lastPayload));

function resetTimer() {
  if (timerId) clearInterval(timerId);
  if (autoRefresh) timerId = setInterval(loadData, 30000);
}

loadData();
resetTimer();
</script>
</body>
</html>
"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def _send(self, code: int, body: bytes, ctype: str):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path in ("/", "/index.html"):
            self._send(200, HTML_PAGE.encode("utf-8"), "text/html; charset=utf-8")
        elif parsed.path == "/api/data":
            qs = parse_qs(parsed.query)
            r = (qs.get("range") or ["24h"])[0]
            f_ts = safe_float((qs.get("from") or [None])[0])
            t_ts = safe_float((qs.get("to") or [None])[0])
            payload = build_api_payload(r, f_ts, t_ts)
            self._send(200, json.dumps(payload, ensure_ascii=False).encode("utf-8"), "application/json; charset=utf-8")
        elif parsed.path == "/api/export.csv":
            if os.path.exists(CSV_PATH):
                with open(CSV_PATH, "rb") as f:
                    data = f.read()
                self.send_response(200)
                self.send_header("Content-Type", "text/csv; charset=utf-8")
                self.send_header("Content-Disposition", 'attachment; filename="watering_telemetry.csv"')
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
            else:
                self._send(404, b"No telemetry CSV yet", "text/plain; charset=utf-8")
        elif parsed.path.startswith("/ota/"):
            fname = os.path.basename(parsed.path[5:])
            ota_path = os.path.join(REPO, "ota", fname)
            if fname.endswith(".bin") and os.path.isfile(ota_path):
                with open(ota_path, "rb") as f:
                    data = f.read()
                self._send(200, data, "application/octet-stream")
            else:
                self._send(404, b"OTA bin not found", "text/plain; charset=utf-8")
        else:
            self._send(404, b"Not Found", "text/plain; charset=utf-8")


def get_lan_ip():
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("192.168.31.1", 80))
        ip = s.getsockname()[0]
        s.close()
        return ip
    except Exception:
        return "127.0.0.1"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=8787)
    args = ap.parse_args()
    srv = ThreadingHTTPServer((args.host, args.port), Handler)
    lan = get_lan_ip()
    print(f"[dashboard] serving Grafana-style UI on http://127.0.0.1:{args.port}/ and http://{lan}:{args.port}/", flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
