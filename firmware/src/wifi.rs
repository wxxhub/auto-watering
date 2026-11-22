//! WiFi 连接（站点模式）。

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};

/// 连接到家庭 WiFi（2.4G）。返回的句柄必须一直持有，否则 WiFi 会停止。
pub fn connect(modem: Modem, ssid: &str, pass: &str) -> Result<BlockingWifi<EspWifi<'static>>> {
    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(modem, sys_loop.clone(), Some(nvs))?,
        sys_loop,
    )?;

    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: ssid
            .try_into()
            .map_err(|_| anyhow::anyhow!("SSID 太长（最多 32 字节）"))?,
        bssid: None,
        auth_method: AuthMethod::WPA2Personal,
        password: pass
            .try_into()
            .map_err(|_| anyhow::anyhow!("密码太长（最多 64 字节）"))?,
        channel: None,
        scan_method: Default::default(),
        pmf_cfg: Default::default(),
    }))?;

    wifi.start()?;
    wifi.connect()?;
    wifi.wait_netif_up()?;
    Ok(wifi)
}
