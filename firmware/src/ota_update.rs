//! OTA：从 URL 下载固件镜像并写入备用槽，完成后激活重启。
//!
//! 配合 sdkconfig 的 ROLLBACK_ENABLE：新镜像启动后会调用
//! `mark_running_slot_valid()`，启动失败则自动回滚旧版本。

use anyhow::{bail, Context, Result};
use embedded_svc::http::client::Client as HttpClient;
use embedded_svc::http::Method;
use esp_idf_svc::http::client::{Configuration as HttpCliConfig, EspHttpConnection};
use esp_idf_svc::ota::EspOta;

/// `on_progress(done, total)`：每写入 4KB 回调一次；total 来自 Content-Length，
/// 服务器未提供时为 0（上层只显示已下载字节数）。供网页进度条使用。
pub fn update_from_url(url: &str, on_progress: impl Fn(usize, usize)) -> Result<()> {
    println!("[ota] downloading {url}");
    let config = HttpCliConfig {
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        ..Default::default()
    };
    let mut client = HttpClient::wrap(EspHttpConnection::new(&config)?);
    let request = client.request(Method::Get, url, &[])?;
    let mut response = request.submit()?;
    if response.status() != 200 {
        bail!("HTTP {}", response.status());
    }
    let total_len: usize = response
        .header("Content-Length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let mut ota = EspOta::new()?;
    let mut update = ota.initiate_update().context("initiate ota")?;

    let mut buf = [0u8; 4096];
    let mut total: usize = 0;
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        update.write(&buf[..n])?;
        total += n;
        on_progress(total, total_len);
    }
    println!("[ota] total {} KB, completing", total / 1024);
    update.complete().context("complete ota")?;
    Ok(())
}
