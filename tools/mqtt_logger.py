#!/usr/bin/env python3
"""
轻量 MQTT 遥测采集脚本：订阅本机 Mosquitto 的：
  - devices/watering/state（实时状态：唤醒 / 入睡前 / 浇水 / 30min 心跳）
  - devices/watering/backfill（断网缓存补报：按设备端原采样时间戳写回历史）
自动落盘到 docs/trial_telemetry.csv、docs/telemetry_events.jsonl 与 docs/trial_run_log.md。
"""
import datetime
import json
import os
import shutil
import subprocess
import time
from typing import Optional, Set

REPO = os.environ.get("WATERING_ROOT") or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MQTT_HOST = os.environ.get("MQTT_HOST", "127.0.0.1")
MQTT_PORT = os.environ.get("MQTT_PORT", "1883")
MOSQUITTO_SUB = os.environ.get("MOSQUITTO_SUB") or shutil.which("mosquitto_sub") or "/opt/homebrew/bin/mosquitto_sub"
CSV_PATH = os.path.join(REPO, "docs", "trial_telemetry.csv")
MD_PATH = os.path.join(REPO, "docs", "trial_run_log.md")
JSONL_PATH = os.path.join(REPO, "docs", "telemetry_events.jsonl")
STATE_CACHE = os.path.join(REPO, "docs", ".last_mqtt_state.json")

TZ_CN = datetime.timezone(datetime.timedelta(hours=8))

last_write_ts = 0.0
last_uptime = -1
last_state = ""
last_count = -1
seen_backfill_ts: Set[int] = set()


def load_seen_timestamps():
    if not os.path.exists(CSV_PATH):
        return
    try:
        with open(CSV_PATH, "r", encoding="utf-8", errors="replace") as f:
            next(f, None)
            for line in f:
                ts_s = line.split(",", 1)[0].strip()
                try:
                    dt = datetime.datetime.fromisoformat(ts_s)
                    seen_backfill_ts.add(int(dt.timestamp()))
                except Exception:
                    pass
    except Exception:
        pass


def append_record(j: dict, reason: str, override_dt: Optional[datetime.datetime] = None):
    now = override_dt if override_dt is not None else datetime.datetime.now(TZ_CN)
    ts_iso = now.strftime("%Y-%m-%dT%H:%M:%S+08:00")
    ts_short = now.strftime("%Y-%m-%d %H:%M")

    bat = j.get("battery") or {}
    bv = bat.get("voltage")
    bp = bat.get("percent")
    moist = float(j.get("moisture") or 0.0) * 100.0
    raw = j.get("moisture_raw") or 0
    cal = j.get("soil_cal") or {}
    dry = cal.get("raw_dry") or 3100
    wet = cal.get("raw_wet") or 1800
    lvl = j.get("level") or ""
    pump_on = 1 if j.get("pump_on") else 0
    dc = j.get("daily_count") or 0
    dl = j.get("daily_limit") or 5
    rssi = j.get("rssi")
    rssi_csv = "" if rssi is None else str(rssi)
    up = int(j.get("uptime_s") or 0)
    slp = j.get("sleep") or {}
    slp_en = 1 if slp.get("enabled") else 0
    modem = 1 if slp.get("modem_sleep") else 0
    state_str = j.get("state") or ""
    rr = j.get("reset_reason") or ""

    sag = j.get("pump_sag") or {}
    drop_mv = sag.get("drop_mv")
    sag_tag = (
        f", sag={drop_mv}mV"
        if isinstance(drop_mv, (int, float))
        and (pump_on or reason in ("watering", "soak", "watered"))
        else ""
    )
    bv_s = f"{bv:.3f}" if isinstance(bv, (int, float)) else ""
    bp_s = str(bp) if bp is not None else ""
    note = f"mqtt:{reason} ({state_str}, {rr}{sag_tag})"

    with open(CSV_PATH, "a", encoding="utf-8") as f:
        f.write(
            f"{ts_iso},1,{bv_s},{bp_s},{moist:.1f},{raw},{dry},{wet},{lvl},{pump_on},{dc},{rssi_csv},{up},{slp_en},{modem},,200,{note}\n"
        )

    ev = {
        "ts": ts_iso,
        "reason": reason,
        "online": 1,
        "battery_v": bv,
        "battery_pct": bp,
        "charge_state": bat.get("charge_state") or "",
        "chrg_pin": bat.get("chrg_pin"),
        "done_pin": bat.get("done_pin"),
        "low_lock": bat.get("low_lock"),
        "bat_src": bat.get("src") or "",
        "moisture_pct": round(moist, 1),
        "moisture_raw": raw,
        "probe_ok": j.get("probe_ok"),
        "raw_dry": dry,
        "raw_wet": wet,
        "water_level": lvl,
        "pump_on": pump_on,
        "pump_sag": sag if sag else None,
        "session_pulses_done": j.get("session_pulses_done"),
        "daily_count": dc,
        "daily_limit": dl,
        "rssi_dbm": rssi if isinstance(rssi, (int, float)) else None,
        "uptime_s": up,
        "sleep_enabled": slp_en,
        "sleep_secs": slp.get("sleep_secs"),
        "modem_sleep": modem,
        "state": state_str,
        "reset_reason": rr,
        "version": j.get("version") or "",
        "weather": j.get("weather"),
    }
    with open(JSONL_PATH, "a", encoding="utf-8") as f:
        f.write(json.dumps(ev, ensure_ascii=False) + "\n")

    bat_md = f"{bv:.2f}V ({bp}%)" if isinstance(bv, (int, float)) else "—"
    slp_md = f"深睡开({slp.get('sleep_secs',1800)}s)" if slp_en else "轻省电(深睡关)"
    pump_md = f"{'开' if pump_on else '关'} / {dc}/{dl}"
    rssi_md = f"{rssi} dBm" if rssi is not None else "offline"

    with open(MD_PATH, "a", encoding="utf-8") as f:
        f.write(
            f"| {ts_short} | {'补报(NVS)' if reason == 'backfill' else '在线(MQTT)'} | {bat_md} | {moist:.1f}% ({raw}) | {dry}/{wet} | {lvl} | {pump_md} | {rssi_md} | {up//60} min | {slp_md} | MQTT自动记录({reason}, `{rr}`, `{state_str}`) |\n"
        )

    seen_backfill_ts.add(int(now.timestamp()))
    print(f"[{ts_short}] recorded ({reason}): bat={bat_md} moist={moist:.1f}%({raw}) up={up}s state={state_str}", flush=True)


def main():
    global last_write_ts, last_uptime, last_state, last_count
    load_seen_timestamps()
    cmd = [
        MOSQUITTO_SUB,
        "-R",
        "-v",
        "-h",
        MQTT_HOST,
        "-p",
        str(MQTT_PORT),
        "-t",
        "devices/watering/state",
        "-t",
        "devices/watering/backfill",
    ]
    while True:
        print(f"[logger] subscribing {MQTT_HOST}:{MQTT_PORT} via {MOSQUITTO_SUB}", flush=True)
        proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        assert proc.stdout is not None
        for line in proc.stdout:
            line = line.strip()
            if " {" not in line:
                continue
            topic, payload = line.split(" ", 1)
            try:
                j = json.loads(payload)
            except Exception:
                continue

            if topic == "devices/watering/backfill":
                ts_unix = j.get("ts_unix")
                if isinstance(ts_unix, (int, float)) and ts_unix > 1_700_000_000:
                    ts_int = int(ts_unix)
                    if any(abs(ts_int - s) <= 5 for s in seen_backfill_ts):
                        continue
                    orig_dt = datetime.datetime.fromtimestamp(ts_int, tz=TZ_CN)
                    append_record(j, "backfill", override_dt=orig_dt)
                else:
                    append_record(j, "backfill")
                continue

            now_iso = datetime.datetime.now(TZ_CN).isoformat()
            with open(STATE_CACHE, "w", encoding="utf-8") as f:
                json.dump({"received_at": now_iso, "data": j}, f, ensure_ascii=False, indent=2)

            now_ts = time.time()
            up = int(j.get("uptime_s") or 0)
            st = str(j.get("state") or "")
            dc = int(j.get("daily_count") or 0)
            pump_on_now = 1 if j.get("pump_on") else 0

            reason = None
            if st.startswith("Sleeping"):
                if st != last_state or now_ts - last_write_ts > 30:
                    reason = "before_sleep"
            elif last_uptime >= 0 and up < last_uptime:
                reason = "wakeup"
            elif last_count >= 0 and dc != last_count:
                reason = "watered"
            elif pump_on_now == 1 or st == "Watering":
                # 抽水期间高频逐秒入库，完整记录压降与湿度爬坡
                reason = "watering"
            elif st == "Soak":
                # 脉冲冷却渗透期间高频入库，记录水分下渗与电压回弹
                reason = "soak"
            elif last_state in ("Watering", "Soak", "手动") and st == "Idle":
                reason = "watered"
            elif now_ts - last_write_ts >= 1500:
                reason = "periodic_30m"

            if reason:
                append_record(j, reason)
                last_write_ts = now_ts

            last_uptime = up
            last_state = st
            last_count = dc
        proc.wait()
        print("[logger] mosquitto_sub exited, reconnecting in 3s...", flush=True)
        time.sleep(3)


if __name__ == "__main__":
    main()
