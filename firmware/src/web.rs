//! 设备状态网页：手机/电脑浏览器直接访问设备 IP 即可查看，
//! 另提供 JSON API 和 OTA 触发入口。

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use embedded_svc::http::Method;
use embedded_svc::io::Write;
use esp_idf_svc::http::server::{Configuration as HttpdConfig, EspHttpServer};

use crate::{PumpMode, Snapshot};

/// OTA 进度（/update 后台线程写，网页 /api/ota 读）。
#[derive(Clone, Default)]
pub struct OtaProgress {
    /// ""=空闲, "downloading"=下载写入中, "rebooting"=完成待重启, "failed"=失败
    pub phase: String,
    /// 已写入字节数
    pub done: usize,
    /// 总字节数（Content-Length），未知为 0
    pub total: usize,
    /// 失败原因（phase=failed 时非空）
    pub error: String,
}

pub fn start(
    state: Arc<Mutex<Snapshot>>,
    ota_progress: Arc<Mutex<OtaProgress>>,
    pump_mode: Arc<Mutex<PumpMode>>,
    pump_duration_cmd: Arc<Mutex<Option<u64>>>,
) -> Result<EspHttpServer<'static>> {
    // 端口 8080：本局域网存在 80 端口劫持（疑似路由器透明代理），80 不可达
    let mut server = EspHttpServer::new(&HttpdConfig {
        http_port: 8080,
        stack_size: 10240,
        ..Default::default()
    })?;

    // 状态主页
    let s = state.clone();
    server.fn_handler("/", Method::Get, move |req| {
        let snap = s.lock().unwrap().clone();
        let html = render_page(&snap);
        req.into_ok_response()?.write_all(html.as_bytes()).map(|_| ())
    })?;

    // JSON API
    let s = state.clone();
    server.fn_handler("/api/status", Method::Get, move |req| {
        let snap = s.lock().unwrap().clone();
        let json = render_json(&snap);
        req.into_response(200, Some("application/json"), &[("Cache-Control", "no-store")])?
            .write_all(json.as_bytes())
            .map(|_| ())
    })?;

    // 水泵手动控制：/pump?cmd=on|off|auto
    let st = state.clone();
    let pm = pump_mode.clone();
    server.fn_handler("/pump", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let cmd = uri.split("cmd=").nth(1).unwrap_or("").split('&').next().unwrap_or("");
        let new_mode = match cmd {
            "on" => PumpMode::ManualOn,
            "off" => PumpMode::ManualOff,
            "auto" => PumpMode::Auto,
            _ => {
                return req
                    .into_status_response(400)?
                    .write_all(b"usage: /pump?cmd=on|off|auto")
                    .map(|_| ());
            }
        };
        // 低水位时拒绝手动开水，保护水泵（干烧）
        if new_mode == PumpMode::ManualOn && st.lock().unwrap().level == "Low" {
            return req
                .into_status_response(409)?
                .write_all(b"pump ON denied: water level is LOW")
                .map(|_| ());
        }
        *pm.lock().unwrap() = new_mode;
        println!("[web] pump mode -> {cmd}");
        req.into_ok_response()?.write_all(b"ok").map(|_| ())
    })?;

    // 配置接口：/config?pump_duration=30
    let pdc = pump_duration_cmd.clone();
    server.fn_handler("/config", Method::Get, move |req| {
        let uri = req.uri().to_string();
        let dur = uri.split("pump_duration=").nth(1).unwrap_or("").split('&').next().unwrap_or("");
        if let Ok(d) = dur.parse::<u64>() {
            *pdc.lock().unwrap() = Some(d);
            println!("[web] pump_duration_s -> {}", d);
            req.into_ok_response()?.write_all(b"ok").map(|_| ())
        } else {
            req.into_status_response(400)?.write_all(b"invalid duration").map(|_| ())
        }
    })?;

    // OTA：/update?url=http://192.168.x.x:8000/watering-firmware.bin
    // 立即返回，下载刷写在后台线程进行，进度经 /api/ota 轮询获取
    let prog = ota_progress.clone();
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
        let _ = std::thread::Builder::new()
            .stack_size(32 * 1024)
            .spawn(move || {
            let cb = |done: usize, total: usize| {
                let mut p = prog_in_thread.lock().unwrap();
                p.done = done;
                p.total = total;
            };
            match crate::ota_update::update_from_url(&url, cb) {
                Ok(()) => {
                    println!("[ota] success, rebooting into new image");
                    prog_in_thread.lock().unwrap().phase = "rebooting".into();
                    thread::sleep(Duration::from_secs(1)); // 给轮询留出最后一拍
                    unsafe { esp_idf_svc::sys::esp_restart() };
                }
                Err(e) => {
                    println!("[ota] failed: {e:#}");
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

    // OTA 进度查询（网页进度条每秒轮询）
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
        req.into_response(200, Some("application/json"), &[("Cache-Control", "no-store")])?
            .write_all(json.as_bytes())
            .map(|_| ())
    })?;

    Ok(server)
}

pub fn render_json(s: &Snapshot) -> String {
    serde_json::json!({
        "version": s.version,
        "ip": s.ip,
        "uptime_s": s.uptime_s,
        "moisture": s.moisture,
        "level": s.level,
        "state": s.state,
        "pump_on": s.pump_on,
        "pump_manual": s.pump_manual,
        "pump_duration_s": s.pump_duration_s,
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
        },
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
        (Some(v), Some(p)) => format!("{:.2}V · {}%", v, p),
        _ => "未接线".to_string(),
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="refresh" content="5"><title>浇花器状态</title>
<style>body{{font-family:system-ui;background:#111;color:#eee;max-width:440px;margin:24px auto;padding:0 12px}}
h1{{font-size:18px}}.c{{background:#1c1c1e;border-radius:12px;padding:14px 16px;margin:10px 0}}
.big{{font-size:44px;font-weight:700}}.m{{color:#888;font-size:13px}}
.r{{display:flex;justify-content:space-between;margin:6px 0}}
input{{width:100%;box-sizing:border-box;margin:6px 0;padding:8px;border-radius:8px;border:1px solid #444;background:#222;color:#eee}}
button{{width:100%;padding:10px;border:0;border-radius:8px;background:#34c759;color:#000;font-weight:700}}</style></head><body>
<h1>🌱 自动浇花器</h1>
<div class="c"><div class="m">土壤湿度</div><div class="big">{pct}%</div></div>
<div class="c">
<div class="r"><span>水泵</span><b>{pump}{pump_mode_badge}</b></div>
<div class="r"><span>水箱水位</span><b>{level}</b></div>
<div class="r"><span>今日浇水</span><b>{}/{}</b></div>
<div class="r"><span>天气</span><b>{weather}</b></div>
<div class="r"><span>电池</span><b>{battery}</b></div>
<div class="r"><span>运行时长</span><b>{} 分钟</b></div>
<div class="r"><span>固件版本</span><b>{}</b></div>
<div class="m">IP {} · 每 5 秒自动刷新 · 数据接口 /api/status</div>
</div>
<div class="c"><div class="m">水泵控制</div>
<div class="r" style="align-items:center;margin-bottom:8px"><span>每次开启时长(秒)</span>
<input id="pdur" type="number" value="{}" style="width:60px;margin:0;display:inline-block;text-align:center" onchange="fetch('/config?pump_duration='+this.value)">
</div>
<div style="display:flex;gap:8px">
<button style="background:#e5484d" onclick="pump('on')">手动开</button>
<button style="background:#888" onclick="pump('off')">手动关</button>
<button onclick="pump('auto')">恢复自动</button>
</div>
<div class="m">手动开 = 无视湿度立即浇水（缺水时拒绝）；恢复自动 = 回到状态机控制</div></div>
<div class="c"><div class="m">固件升级（OTA）</div>
<input id="u" placeholder="http://192.168.x.x:8000/watering-firmware.bin">
<button onclick="ota()">下载并升级</button>
<div id="otaui" style="display:none;margin-top:10px">
<div class="m" id="otatext">准备中…</div>
<div style="background:#333;border-radius:6px;height:12px;overflow:hidden;margin-top:4px"><div id="otabar" style="background:#34c759;height:12px;width:0%;transition:width .5s"></div></div>
</div>
<div class="m">升级完成后设备自动重启，失败自动回滚旧版本</div></div>
<script>function pump(c){{fetch('/pump?cmd='+c).then(r=>r.status==200?r.text():r.text()).then(t=>{{alert(t);location.reload()}})}}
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
t.textContent='升级失败：'+j.error+'（旧版本不受影响）';b.style.background='#e5484d';sessionStorage.removeItem('ota');
}}else{{
t.textContent='升级完成，设备已恢复（v'+j.version+'）';b.style.width='100%';b.style.background='#34c759';sessionStorage.removeItem('ota');setTimeout(()=>location.reload(),1500);
}}
}}).catch(()=>{{document.getElementById('otatext').textContent='设备重启中，等待恢复…（约 1 分钟）';setTimeout(pollOta,3000)}});
}}
if(sessionStorage.getItem('ota'))pollOta();</script>
</body></html>"#,
        s.daily_count, s.daily_limit, s.uptime_s / 60, s.version, s.ip, s.pump_duration_s
    )
}
