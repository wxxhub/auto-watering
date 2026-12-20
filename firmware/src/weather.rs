//! Open-Meteo 天气获取（免费、无需 API key、HTTPS）。

use anyhow::{bail, Context, Result};
use embedded_svc::http::client::Client as HttpClient;
use embedded_svc::http::Method;
use esp_idf_svc::http::client::{Configuration as HttpCliConfig, EspHttpConnection};

#[derive(Clone, Debug)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
    pub city: String,
}

/// 调试用：GET 任意 http(s) URL，返回 (状态码, 前 2KB 正文)。供串口控制台自测。
#[allow(dead_code)]
pub fn fetch_url(url: &str) -> Result<(u16, String)> {
    let mut client = HttpClient::wrap(EspHttpConnection::new(&HttpCliConfig {
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        ..Default::default()
    })?);
    let request = client.request(Method::Get, url, &[])?;
    let mut response = request.submit()?;
    let status = response.status();
    let mut body = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 || body.len() > 2048 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    Ok((status, String::from_utf8_lossy(&body).to_string()))
}

/// IP 地理定位（免 key，城市级精度）。开机联网后调用一次，
/// 拿到经纬度供天气查询使用，搬家自动跟随。
pub fn locate() -> Result<Location> {
    let mut client = HttpClient::wrap(EspHttpConnection::new(&HttpCliConfig {
        buffer_size: Some(1024),
        buffer_size_tx: Some(512),
        ..Default::default()
    })?);
    let url = "http://ip-api.com/json/?fields=status,lat,lon,city&lang=zh-CN";
    let request = client.request(Method::Get, url, &[])?;
    let mut response = request.submit()?;
    if response.status() != 200 {
        bail!("locate HTTP {}", response.status());
    }
    let mut body = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    let v: serde_json::Value = serde_json::from_slice(&body).context("parse location json")?;
    if v["status"].as_str() != Some("success") {
        bail!("locate status not success");
    }
    Ok(Location {
        lat: v["lat"].as_f64().unwrap_or(0.0),
        lon: v["lon"].as_f64().unwrap_or(0.0),
        city: v["city"].as_str().unwrap_or("未知").to_string(),
    })
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub temp_c: f32,
    pub rain_mm: f32,
    #[allow(dead_code)]
    pub code: u16,
    pub desc: String,
}

/// WMO 天气代码 → 中文描述
fn code_desc(code: u16) -> String {
    let s = match code {
        0 => "晴",
        1 => "大致晴朗",
        2 => "多云",
        3 => "阴",
        45 | 48 => "雾",
        51 | 53 | 55 => "毛毛雨",
        56 | 57 => "冻毛毛雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        66 | 67 => "冻雨",
        71 => "小雪",
        73 => "中雪",
        75 => "大雪",
        77 => "雪粒",
        80 => "小阵雨",
        81 => "阵雨",
        82 => "强阵雨",
        85 | 86 => "阵雪",
        95 => "雷雨",
        96 | 99 => "雷雨伴冰雹",
        _ => "未知",
    };
    s.to_string()
}

pub fn fetch(lat: f64, lon: f64) -> Result<Weather> {
    let config = HttpCliConfig {
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        buffer_size: Some(2048),
        buffer_size_tx: Some(1024),
        ..Default::default()
    };
    let mut client = HttpClient::wrap(EspHttpConnection::new(&config)?);

    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}\
         &current=temperature_2m,precipitation,weather_code&timezone=auto"
    );
    let request = client.request(Method::Get, &url, &[])?;
    let mut response = request.submit()?;
    if response.status() != 200 {
        bail!("weather HTTP {}", response.status());
    }

    let mut body = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
        if body.len() > 32 * 1024 {
            bail!("weather response too big");
        }
    }

    let v: serde_json::Value = serde_json::from_slice(&body).context("parse weather json")?;
    let cur = v.get("current").context("no current field")?;
    let temp = cur["temperature_2m"].as_f64().unwrap_or(0.0) as f32;
    let rain = cur["precipitation"].as_f64().unwrap_or(0.0) as f32;
    let code = cur["weather_code"].as_u64().unwrap_or(0) as u16;
    Ok(Weather { temp_c: temp, rain_mm: rain, code, desc: code_desc(code) })
}
