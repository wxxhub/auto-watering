//! 设备状态网页：手机/电脑浏览器直接访问设备 IP 即可查看与远程调试、校准、休眠、OTA。

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use embedded_svc::http::Method;
use embedded_svc::io::Write;
use esp_idf_svc::http::server::{Configuration as HttpdConfig, EspHttpServer};

use crate::{ConfigUpdate, LogRing, PumpMode, Snapshot};

/// OTA 进度（/update 后台线程写，网页 /api/ota 读）。
#[derive(Clone, Default)]
pub struct OtaProgress {
    /// ""=空闲, "downloading"=下载写入中, "rebooting"=完成待重启, "failed"=失败
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub error: String,
}

fn query_param<'a>(uri: &'a str, key: &str) -> Option<&'a str> {
    let qs = uri.split('?').nth(1)?;
    for pair in qs.split('&') {
        let mut it = pair.splitn(2, '=');
        if it.next() == Some(key) {
            return it.next();
        }
    }
    None
}

pub fn start(
    state: Arc<Mutex<Snapshot>>,
    ota_progress: Arc<Mutex<OtaProgress>>,
    pump_mode: Arc<Mutex<PumpMode>>,
    cfg_update: Arc<Mutex<ConfigUpdate>>,
    logs: LogRing,
) -> Result<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&HttpdConfig {
        http_port: 8080,
        stack_size: 12288,
        max_uri_handlers: 16,
        ..Default::default()
    })?;

    // 状态主页
    let s = state.clone();
    server.fn_handler("/", Method::Get, move |req| {
        let snap = s.lock().unwrap().clone();
        let html = render_page(&snap);
        req.into_ok_response()?
            .write_all(html.as_bytes())
            .map(|_| ())
    })?;

    // JSON API
    let s = state.clone();
    server.fn_handler("/api/status", Method::Get, move |req| {
        let snap = s.lock().unwrap().clone();
        let json = render_json(&snap);
        req.into_response(
            200,
            Some("application/json"),
            &[("Cache-Control", "no-store")],
        )?
        .write_all(json.as_bytes())
        .map(|_| ())
    })?;

    // 远程调试日志：最近 60 行
    let lg = logs.clone();
    server.fn_handler("/api/logs", Method::Get, move |req| {
        let body = lg.dump();
        req.into_response(
            200,
            Some("text/plain; charset=utf-8"),
            &[("Cache-Control", "no-store")],
        )?
        .write_all(body.as_bytes())
        .map(|_| ())
    })?;

    // 水泵手动控制：/pump?cmd=on|schedule|direct|off|auto
    let st = state.clone();
    let pm = pump_mode.clone();
    let lg = logs.clone();
    server.fn_handler("/pump", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let cmd = query_param(&uri, "cmd").unwrap_or("");
        let new_mode = match cmd {
            "on" | "schedule" => PumpMode::ManualSchedule,
            "direct" => PumpMode::DirectOn,
            "off" => PumpMode::ManualOff,
            "auto" => PumpMode::Auto,
            _ => {
                return req
                    .into_status_response(400)?
                    .write_all(b"usage: /pump?cmd=on|direct|off|auto")
                    .map(|_| ());
            }
        };
        if matches!(new_mode, PumpMode::ManualSchedule | PumpMode::DirectOn) {
            let snap = st.lock().unwrap();
            if snap.level == "Low" {
                return req
                    .into_status_response(409)?
                    .write_all(b"pump ON denied: water level is LOW")
                    .map(|_| ());
            }
            if snap.batt_low_lock {
                return req
                    .into_status_response(409)?
                    .write_all(b"pump ON denied: battery low (<3.40V)")
                    .map(|_| ());
            }
        }
        *pm.lock().unwrap() = new_mode;
        lg.push(format!("[web] pump mode -> {cmd}"));
        req.into_ok_response()?.write_all(b"ok").map(|_| ())
    })?;

    // 远程配置接口：/config?pump_duration=30&raw_dry=...&raw_wet=...&sleep_enabled=0|1&sleep_secs=1800&awake_secs=60&modem_sleep=0|1&hold_awake=0|1
    let cu = cfg_update.clone();
    let st = state.clone();
    server.fn_handler("/config", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let mut changed = false;
        let mut u = cu.lock().unwrap();

        if let Some(v) = query_param(&uri, "pump_duration").and_then(|x| x.parse::<u64>().ok()) {
            u.pump_duration_s = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "pulse_pause").and_then(|x| x.parse::<u64>().ok()) {
            u.pulse_pause_s = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "pulse_count").and_then(|x| x.parse::<u32>().ok()) {
            u.pulse_count = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "daily_limit").and_then(|x| x.parse::<u32>().ok()) {
            u.daily_limit = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "pump_power").and_then(|x| x.parse::<u8>().ok()) {
            u.pump_power_pct = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "pump_freq").and_then(|x| x.parse::<u16>().ok()) {
            u.pump_freq_hz = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "pump_kick").and_then(|x| x.parse::<u8>().ok()) {
            u.pump_kick_pct = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "raw_dry") {
            let val = if v == "now" {
                Some(st.lock().unwrap().moisture_raw)
            } else {
                v.parse::<u16>().ok()
            };
            if let Some(n) = val.filter(|&n| n > 0) {
                u.raw_dry = Some(n);
                changed = true;
            }
        }
        if let Some(v) = query_param(&uri, "raw_wet") {
            let val = if v == "now" {
                Some(st.lock().unwrap().moisture_raw)
            } else {
                v.parse::<u16>().ok()
            };
            if let Some(n) = val.filter(|&n| n > 0) {
                u.raw_wet = Some(n);
                changed = true;
            }
        }
        if let Some(v) = query_param(&uri, "sleep_enabled") {
            u.sleep_enabled = Some(v == "1" || v == "true");
            changed = true;
        }
        if let Some(v) = query_param(&uri, "sleep_secs").and_then(|x| x.parse::<u64>().ok()) {
            u.sleep_secs = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "awake_secs").and_then(|x| x.parse::<u64>().ok()) {
            u.awake_secs = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "modem_sleep") {
            u.modem_sleep = Some(v == "1" || v == "true");
            changed = true;
        }
        if let Some(v) = query_param(&uri, "hold_awake") {
            u.hold_awake = Some(v == "1" || v == "true");
            changed = true;
        }
        if let Some(v) = query_param(&uri, "vin_gpio") {
            u.vin_gpio = Some(v == "1" || v == "true");
            changed = true;
        }
        if let Some(v) = query_param(&uri, "oled_mode").and_then(|x| x.parse::<u8>().ok()) {
            u.oled_mode = Some(v & 3);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "mqtt_url") {
            u.mqtt_url = Some(url_decode(v));
            changed = true;
        }
        if let Some(v) = query_param(&uri, "moisture_threshold").and_then(|x| x.parse::<u8>().ok()) {
            u.moisture_threshold_pct = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "water_start_h").and_then(|x| x.parse::<u8>().ok()) {
            u.water_start_h = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "water_end_h").and_then(|x| x.parse::<u8>().ok()) {
            u.water_end_h = Some(v);
            changed = true;
        }
        if let Some(v) = query_param(&uri, "night_sleep_secs").and_then(|x| x.parse::<u64>().ok()) {
            u.night_sleep_secs = Some(v);
            changed = true;
        }

        if changed {
            req.into_ok_response()?.write_all(b"ok").map(|_| ())
        } else {
            req.into_status_response(400)?
                .write_all(b"no valid config param")
                .map(|_| ())
        }
    })?;

    // 立即测试深睡：/sleep_now?secs=60
    let cu = cfg_update.clone();
    server.fn_handler("/sleep_now", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let secs = query_param(&uri, "secs")
            .and_then(|x| x.parse::<u64>().ok())
            .unwrap_or(60)
            .clamp(15, 3600);
        cu.lock().unwrap().sleep_now_secs = Some(secs);
        let msg = format!("entering deep sleep for {secs}s...");
        req.into_ok_response()?
            .write_all(msg.as_bytes())
            .map(|_| ())
    })?;

    // 远程控制 OLED 亮屏 / 息屏 / 演示浇花充电动画：/display?cmd=on|off|demo
    let cu = cfg_update.clone();
    server.fn_handler("/display", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let cmd = query_param(&uri, "cmd").unwrap_or("on");
        if cmd == "demo" {
            let secs = query_param(&uri, "secs")
                .and_then(|x| x.parse::<u64>().ok())
                .unwrap_or(20);
            cu.lock().unwrap().oled_demo_secs = Some(secs);
        } else {
            cu.lock().unwrap().oled_wake = Some(cmd != "off");
        }
        req.into_ok_response()?.write_all(b"ok").map(|_| ())
    })?;

    // 远程重启：/reboot
    let lg = logs.clone();
    server.fn_handler("/reboot", Method::Get, move |req| {
        lg.push("[web] reboot requested");
        thread::spawn(|| {
            thread::sleep(Duration::from_millis(500));
            unsafe { esp_idf_svc::sys::esp_restart() };
        });
        req.into_ok_response()?.write_all(b"rebooting...").map(|_| ())
    })?;

    // OTA：/update?url=http://192.168.x.x:8000/watering-firmware.bin
    let prog = ota_progress.clone();
    let lg = logs.clone();
    server.fn_handler("/update", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let url = uri.split("url=").nth(1).map(str::to_string);
        let Some(url) = url.filter(|u| u.starts_with("http")) else {
            return req
                .into_status_response(400)?
                .write_all(b"missing ?url=http://...")
                .map(|_| ());
        };
        {
            let mut p = prog.lock().unwrap();
            if p.phase == "downloading" {
                return req
                    .into_status_response(409)?
                    .write_all(b"update already in progress")
                    .map(|_| ());
            }
            *p = OtaProgress {
                phase: "downloading".into(),
                ..Default::default()
            };
        }

        let prog_in_thread = prog.clone();
        let lg_thread = lg.clone();
        let _ = std::thread::Builder::new()
            .stack_size(32 * 1024)
            .spawn(move || {
                lg_thread.push(format!("[ota] starting from {url}"));
                let cb = |done: usize, total: usize| {
                    let mut p = prog_in_thread.lock().unwrap();
                    p.done = done;
                    p.total = total;
                };
                match crate::ota_update::update_from_url(&url, cb) {
                    Ok(()) => {
                        lg_thread.push("[ota] success, rebooting into new image");
                        prog_in_thread.lock().unwrap().phase = "rebooting".into();
                        thread::sleep(Duration::from_secs(1));
                        unsafe { esp_idf_svc::sys::esp_restart() };
                    }
                    Err(e) => {
                        lg_thread.push(format!("[ota] failed: {e:#}"));
                        let mut p = prog_in_thread.lock().unwrap();
                        p.phase = "failed".into();
                        p.error = format!("{e:#}");
                    }
                }
            });

        req.into_ok_response()?
            .write_all(b"OTA started, device will reboot when done.")
            .map(|_| ())
    })?;

    // OTA 进度查询
    let prog = ota_progress.clone();
    let st = state.clone();
    server.fn_handler("/api/ota", Method::Get, move |req| {
        let p = prog.lock().unwrap().clone();
        let version = st.lock().unwrap().version;
        let json = serde_json::json!({
            "version": version,
            "phase": p.phase,
            "done": p.done,
            "total": p.total,
            "error": p.error,
        })
        .to_string();
        req.into_response(
            200,
            Some("application/json"),
            &[("Cache-Control", "no-store")],
        )?
        .write_all(json.as_bytes())
        .map(|_| ())
    })?;

    Ok(server)
}

pub fn render_json(s: &Snapshot) -> String {
    serde_json::json!({
        "version": s.version,
        "ota_slot": s.ota_slot,
        "reset_reason": s.reset_reason,
        "ip": s.ip,
        "rssi": s.rssi,
        "uptime_s": s.uptime_s,
        "moisture": s.moisture,
        "moisture_raw": s.moisture_raw,
        "probe_ok": s.probe_ok,
        "soil_cal": {
            "raw_dry": s.raw_dry,
            "raw_wet": s.raw_wet,
        },
        "level": s.level,
        "state": s.state,
        "pump_on": s.pump_on,
        "pump_manual": s.pump_manual,
        "pump_duration_s": s.pump_duration_s,
        "pulse_pause_s": s.pulse_pause_s,
        "pulse_count": s.pulse_count,
        "session_pulses_done": s.session_pulses_done,
        "pump_power_pct": s.pump_power_pct,
        "pump_freq_hz": s.pump_freq_hz,
        "pump_kick_pct": s.pump_kick_pct,
        "brownout_lock": s.brownout_lock,
        "pump_sag": {
            "v_pre": s.pump_v_pre,
            "v_min": s.pump_v_min,
            "v_steady": s.pump_v_steady,
            "drop_mv": s.pump_v_drop_mv,
        },
        "daily_count": s.daily_count,
        "daily_limit": s.daily_limit,
        "wifi_ok": s.wifi_ok,
        "city": s.city,
        "weather": {
            "desc": s.weather_desc,
            "temp_c": s.temp_c,
            "rain_mm": s.rain_mm,
        },
        "battery": {
            "voltage": s.battery_v,
            "percent": s.battery_pct,
            "charge_state": s.charge_state,
            "low_lock": s.batt_low_lock,
            "vin_gpio": s.vin_gpio,
            "chrg_pin": s.chrg_pin,
            "done_pin": s.done_pin,
            "src": s.batt_src,
        },
        "sleep": {
            "enabled": s.sleep_enabled,
            "sleep_secs": s.sleep_secs,
            "night_sleep_secs": s.night_sleep_secs,
            "awake_secs": s.awake_secs,
            "modem_sleep": s.modem_sleep,
            "hold_awake": s.hold_awake,
            "sleep_in_s": s.sleep_in_s,
        },
        "mqtt_url": s.mqtt_url,
        "moisture_threshold_pct": s.moisture_threshold_pct,
        "water_start_h": s.water_start_h,
        "water_end_h": s.water_end_h,
        "oled_on": s.oled_on,
        "oled_mode": s.oled_mode,
    })
    .to_string()
}

fn render_page(s: &Snapshot) -> String {
    let pct = (s.moisture * 100.0).round();
    let pump = if s.pump_on { "开 💧" } else { "关" };
    let pump_mode_badge = if s.pump_manual { "（手动）" } else { "" };
    let level = if s.level == "Low" { "缺水 ⚠️" } else { "正常" };
    let weather = if !s.weather_desc.is_empty() {
        format!(
            "{} · {} · {:.0}°C · 降水 {:.1}mm",
            if s.city.is_empty() { "—" } else { &s.city },
            s.weather_desc,
            s.temp_c.unwrap_or(0.0),
            s.rain_mm.unwrap_or(0.0)
        )
    } else {
        "—".to_string()
    };
    let battery = match (s.battery_v, s.battery_pct) {
        (Some(v), Some(p)) => {
            let tag = match s.charge_state.as_str() {
                "Charging" => " ⚡ 充电中",
                "Full" => " ✅ 已充满",
                _ if s.batt_low_lock => " ⚠️ 低电禁泵",
                _ => "",
            };
            format!("{:.2}V · {}% ({}){}", v, p, s.batt_src, tag)
        }
        _ => match s.charge_state.as_str() {
            "Charging" => "未接电压线 · ⚡ 充电中".to_string(),
            "Full" => "未接电压线 · ✅ 已充满".to_string(),
            _ => "未接线".to_string(),
        },
    };
    let probe_hint = if s.probe_ok {
        String::new()
    } else {
        " · ⚠️ 探头未接/异常（已禁止自动抽水）".to_string()
    };
    let vin_checked = if s.vin_gpio { "checked" } else { "" };
    let rssi = s
        .rssi
        .map(|r| format!("{r} dBm"))
        .unwrap_or_else(|| "—".into());
    let sleep_status = if !s.sleep_enabled {
        "关闭（常在线）".to_string()
    } else if s.hold_awake {
        "已暂停（调试保持唤醒）".to_string()
    } else if let Some(sec) = s.sleep_in_s {
        format!("开启 · {sec}s 后入睡")
    } else {
        "开启".to_string()
    };
    let sleep_checked = if s.sleep_enabled { "checked" } else { "" };
    let modem_checked = if s.modem_sleep { "checked" } else { "" };
    let hold_btn = if s.hold_awake {
        r#"<button style="background:#888" onclick="cfg('hold_awake=0')">恢复自动休眠</button>"#
    } else {
        r#"<button style="background:#f5a623" onclick="cfg('hold_awake=1')">暂停本次休眠（调试）</button>"#
    };

    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>浇花器状态</title>
<style>body{{font-family:system-ui;background:#111;color:#eee;max-width:460px;margin:20px auto;padding:0 12px}}
h1{{font-size:18px}}.c{{background:#1c1c1e;border-radius:12px;padding:14px 16px;margin:10px 0}}
.big{{font-size:42px;font-weight:700}}.m{{color:#888;font-size:12px;margin-top:4px}}
.r{{display:flex;justify-content:space-between;align-items:center;margin:6px 0}}
input[type=text],input[type=number]{{width:100%;box-sizing:border-box;margin:4px 0;padding:7px;border-radius:8px;border:1px solid #444;background:#222;color:#eee}}
.ni{{width:78px !important;margin:0 !important;text-align:center}}
button{{width:100%;padding:9px;border:0;border-radius:8px;background:#34c759;color:#000;font-weight:700;cursor:pointer}}
.row{{display:flex;gap:8px;margin-top:8px}}
pre{{background:#000;color:#9f9;padding:8px;border-radius:8px;font-size:11px;max-height:220px;overflow:auto;white-space:pre-wrap}}</style></head><body>
<h1>🌱 自动浇花器 <span class="m">v{ver} ({slot})</span></h1>
<div class="c">
  <div class="m">土壤湿度（ADC 原始值: {raw} · 干={dry} / 湿={wet}{probe_hint}）</div>
  <div class="big">{pct}%</div>
  <div class="row">
    <button style="background:#d97706;color:#fff" onclick="cfg('raw_dry=now')">设当前为干(0%)</button>
    <button style="background:#0ea5e9;color:#fff" onclick="cfg('raw_wet=now')">设当前为湿(100%)</button>
  </div>
  <div class="row" style="align-items:center">
    <span class="m">干</span><input id="rdry" class="ni" type="number" value="{dry}">
    <span class="m">湿</span><input id="rwet" class="ni" type="number" value="{wet}">
    <button style="background:#555;color:#fff" onclick="cfg('raw_dry='+rdry.value+'&raw_wet='+rwet.value)">保存标定</button>
  </div>
</div>

<div class="c">
  <div class="r"><span>水泵</span><b>{pump}{pump_mode_badge}</b></div>
  <div class="r"><span>水箱水位</span><b>{level}</b></div>
  <div class="r"><span>今日浇水</span><b>{dc}/{dl}</b></div>
  <div class="r"><span>天气</span><b>{weather}</b></div>
  <div class="r"><span>电池</span><b>{battery}</b></div>
  <div class="r"><span>休眠状态</span><b>{sleep_status}</b></div>
  <div class="r"><span>Wi-Fi / 运行</span><b>{rssi} · {up} 分钟</b></div>
  <div class="m">IP {ip} · {rst} · /api/status · /api/logs</div>
</div>

<div class="c">
  <div class="m">水泵控制（脉冲分段浇水 · 存 NVS）</div>
  <div class="r"><span>单次脉冲时长(秒)</span>
    <input id="pdur" class="ni" type="number" min="2" max="120" value="{pdur}" onchange="cfg('pump_duration='+this.value)">
  </div>
  <div class="r"><span>脉冲间歇冷却(秒)</span>
    <input id="ppau" class="ni" type="number" min="3" max="300" value="{ppau}" onchange="cfg('pulse_pause='+this.value)">
  </div>
  <div class="r"><span>单次浇水脉冲次数</span>
    <input id="pcnt" class="ni" type="number" min="1" max="20" value="{pcnt}" onchange="cfg('pulse_count='+this.value)">
  </div>
  <div class="r"><span>水泵 PWM 功率上限(%,软启动)</span>
    <input id="ppwr" class="ni" type="number" min="40" max="100" value="{ppwr}" onchange="cfg('pump_power='+this.value)">
  </div>
  <div class="r"><span>每日最多浇水次数</span>
    <input id="dlim" class="ni" type="number" min="1" max="10" value="{dlim}" onchange="cfg('daily_limit='+this.value)">
  </div>
  <div class="r"><span>低于此湿度自动浇水(%)</span>
    <input id="mthr" class="ni" type="number" min="10" max="90" value="{mthr}" onchange="cfg('moisture_threshold='+this.value)">
  </div>
  <div class="r"><span>自动浇水时段(0~0=按季节日照)</span>
    <span><input id="wsh" class="ni" style="width:48px" type="number" min="0" max="23" value="{wsh}" onchange="cfg('water_start_h='+this.value)"> ~ <input id="weh" class="ni" style="width:48px" type="number" min="0" max="24" value="{weh}" onchange="cfg('water_end_h='+this.value)"></span>
  </div>
  <div class="row">
    <button style="background:#0ea5e9;color:#fff" onclick="pump('on')">手动开始(走调度)</button>
    <button style="background:#e5484d;color:#fff" onclick="pump('off')">停止</button>
    <button onclick="pump('auto')">恢复自动</button>
  </div>
  <div class="row">
    <button style="background:#d97706;color:#fff" onclick="pump('direct')">⚡ 直接开泵(不走调度)</button>
    <button style="background:#666;color:#fff" onclick="pump('off')">⏹ 直接关泵</button>
  </div>
</div>

<div class="c">
  <div class="m">省电与深度睡眠（存 NVS）</div>
  <div class="r"><label><input type="checkbox" {modem_checked} onchange="cfg('modem_sleep='+(this.checked?1:0))"> Wi-Fi 轻省电（常在线，省电 ~40%）</label></div>
  <div class="r"><label><input type="checkbox" {sleep_checked} onchange="cfg('sleep_enabled='+(this.checked?1:0))"> 启用深度睡眠（省电最猛）</label></div>
  <div class="r"><span>休眠(秒) / 夜间(秒) / 唤醒(秒)</span>
    <span style="display:flex;gap:4px">
      <input id="ss" class="ni" type="number" value="{ss}" style="width:68px">
      <input id="ns" class="ni" type="number" value="{ns}" style="width:68px">
      <input id="aw" class="ni" type="number" value="{aw}" style="width:54px">
    </span>
  </div>
  <div class="row">
    <button style="background:#555;color:#fff" onclick="cfg('sleep_secs='+ss.value+'&night_sleep_secs='+ns.value+'&awake_secs='+aw.value)">保存休眠时长</button>
    {hold_btn}
  </div>
  <div class="row">
    <button style="background:#6366f1;color:#fff" onclick="testSleep()">测试深睡 60 秒（验 UPS）</button>
  </div>
  <div class="r"><label><input type="checkbox" {vin_checked} onchange="cfg('vin_gpio='+(this.checked?1:0))"> 启用 J10 硬件充电检测（IO34=CHRG / IO35=DONE）</label></div>
  <div class="row">
    <button style="background:#0ea5e9;color:#fff" onclick="fetch('/display?cmd=on').then(()=>location.reload())">点亮屏幕 30s（当前：{oled_txt}）</button>
    <button style="background:#555;color:#fff" onclick="fetch('/display?cmd=off').then(()=>location.reload())">立即息屏</button>
  </div>
  <div class="row">
    <button style="background:#10b981;color:#000" onclick="fetch('/display?cmd=demo').then(()=>location.reload())">🌱 预览浇花充电动画（20s）</button>
  </div>
  <div class="m" style="margin-top:8px">屏幕方向（当前：模式 {omode}，不满意一键切换并保存）</div>
  <div class="row">
    <button style="background:#444;color:#fff" onclick="cfg('oled_mode=0')">0:正常</button>
    <button style="background:#444;color:#fff" onclick="cfg('oled_mode=1')">1:镜像</button>
    <button style="background:#444;color:#fff" onclick="cfg('oled_mode=2')">2:倒180</button>
    <button style="background:#444;color:#fff" onclick="cfg('oled_mode=3')">3:倒镜像</button>
  </div>
  <div class="m">屏幕平时默认长关省电；仅充电中常亮播放动画，或按 BOOT/IO4 键及网页手动点亮 30 秒。低电 &lt;3.40V 禁泵、&lt;3.25V 自动软关机。</div>
</div>

<div class="c">
  <div class="m">MQTT 上报地址（存 NVS，留空关闭，下次唤醒/重启生效）</div>
  <input id="murl" type="text" value="{murl}" placeholder="mqtt://192.168.31.251:1883">
  <div class="row">
    <button style="background:#0ea5e9;color:#fff" onclick="cfg('mqtt_url='+encodeURIComponent(murl.value))">保存上报地址</button>
  </div>
</div>

<div class="c">
  <div class="m">远程调试与固件升级（OTA）</div>
  <input id="u" type="text" placeholder="http://192.168.31.251:8787/ota/watering-firmware-v0.4.17.bin">
  <div class="row">
    <button onclick="ota()">无线 OTA 升级</button>
    <button style="background:#888;color:#fff" onclick="if(confirm('重启设备？'))fetch('/reboot').then(()=>setTimeout(()=>location.reload(),6000))">重启</button>
  </div>
  <div id="otaui" style="display:none;margin-top:8px">
    <div class="m" id="otatext">准备中…</div>
    <div style="background:#333;border-radius:6px;height:10px;overflow:hidden;margin-top:4px"><div id="otabar" style="background:#34c759;height:10px;width:0%;transition:width .5s"></div></div>
  </div>
  <div class="row"><button style="background:#333;color:#eee" onclick="loadLogs()">查看/刷新远程日志</button></div>
  <pre id="logs" style="display:none"></pre>
</div>

<script>
function cfg(q){{fetch('/config?'+q).then(r=>r.text()).then(t=>{{if(t!='ok')alert(t);location.reload()}})}}
function pump(c){{fetch('/pump?cmd='+c).then(r=>r.text()).then(t=>{{if(t!='ok')alert(t);location.reload()}})}}
function testSleep(){{if(confirm('立即进入深睡 60 秒以测试电池板是否会断电？'))fetch('/sleep_now?secs=60').then(r=>r.text()).then(t=>alert(t))}}
function loadLogs(){{var el=document.getElementById('logs');el.style.display='block';el.textContent='加载中…';fetch('/api/logs').then(r=>r.text()).then(t=>el.textContent=t)}}
function ota(){{sessionStorage.setItem('ota','1');pollOta();fetch('/update?url='+document.getElementById('u').value)}}
function pollOta(){{
  document.getElementById('otaui').style.display='block';
  fetch('/api/ota').then(r=>r.json()).then(j=>{{
    var t=document.getElementById('otatext'),b=document.getElementById('otabar');
    if(j.phase=='downloading'){{
      var p=j.total>0?Math.round(j.done*100/j.total):0;
      t.textContent='下载写入中 '+(j.done/1024|0)+' KB'+(j.total>0?' / '+(j.total/1024|0)+' KB（'+p+'%）':'');
      b.style.width=(p||5)+'%';setTimeout(pollOta,1000);
    }}else if(j.phase=='rebooting'){{
      t.textContent='刷写完成，设备重启中…';b.style.width='100%';setTimeout(pollOta,2000);
    }}else if(j.phase=='failed'){{
      t.textContent='升级失败：'+j.error;b.style.background='#e5484d';sessionStorage.removeItem('ota');
    }}else{{
      t.textContent='升级完成（v'+j.version+'）';b.style.width='100%';sessionStorage.removeItem('ota');setTimeout(()=>location.reload(),1500);
    }}
  }}).catch(()=>{{document.getElementById('otatext').textContent='设备重启中，等待恢复…';setTimeout(pollOta,3000)}});
}}
if(sessionStorage.getItem('ota'))pollOta();
setInterval(()=>{{var a=document.activeElement;if(!a||a.tagName!='INPUT')if(!sessionStorage.getItem('ota')&&document.getElementById('logs').style.display=='none')location.reload()}},8000);
</script>
</body></html>"#,
        ver = s.version,
        slot = s.ota_slot,
        raw = s.moisture_raw,
        probe_hint = probe_hint,
        dry = s.raw_dry,
        wet = s.raw_wet,
        pct = pct,
        pump = pump,
        pump_mode_badge = pump_mode_badge,
        level = level,
        dc = s.daily_count,
        dl = s.daily_limit,
        weather = weather,
        battery = battery,
        sleep_status = sleep_status,
        rssi = rssi,
        up = s.uptime_s / 60,
        ip = s.ip,
        rst = s.reset_reason,
        pdur = s.pump_duration_s,
        ppau = s.pulse_pause_s,
        pcnt = s.pulse_count,
        ppwr = s.pump_power_pct,
        dlim = s.daily_limit,
        mthr = s.moisture_threshold_pct,
        wsh = s.water_start_h,
        weh = s.water_end_h,
        modem_checked = modem_checked,
        sleep_checked = sleep_checked,
        vin_checked = vin_checked,
        ss = s.sleep_secs,
        ns = s.night_sleep_secs,
        aw = s.awake_secs,
        murl = s.mqtt_url,
        hold_btn = hold_btn,
        oled_txt = if s.oled_on { "亮" } else { "灭" },
        omode = s.oled_mode,
    )
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
