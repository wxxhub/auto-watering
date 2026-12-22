//! WiFi 连接（站点模式）。

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};
use std::time::Duration;

/// 单次 WiFi 连接硬超时（秒）：连不上立刻放弃重试，绝不长时间开射频空烧电池。
const CONNECT_ATTEMPT_TIMEOUT_SECS: u64 = 8;
/// 静态 IP 就绪等待硬超时（秒）。
const NETIF_UP_TIMEOUT_SECS: u64 = 3;

/// 连接到家庭 WiFi（2.4G）。返回的句柄必须一直持有，否则 WiFi 会停止。
/// `nvs`：默认 NVS 分区实例，由调用方（main）take 后传入，
/// 与浇花计数持久化共用同一分区（EspDefaultNvsPartition 是单例，不可二次 take）。
pub fn connect(
    modem: Modem,
    ssid: &str,
    pass: &str,
    nvs: EspDefaultNvsPartition,
) -> Result<BlockingWifi<EspWifi<'static>>> {
    let sys_loop = EspSystemEventLoop::take()?;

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
    // 连接前即配置静态 IP，彻底跳过 DHCP 协商等待与旧 IP 冲突，连上即秒通。
    unsafe { set_static_ip(wifi.wifi().sta_netif())? };

    let mut last_err = None;
    for attempt in 1..=2 {
        let res = wifi
            .wifi_mut()
            .connect()
            .and_then(|_| {
                wifi.wifi_wait_while(
                    || wifi.wifi().is_connected().map(|s| !s),
                    Some(Duration::from_secs(CONNECT_ATTEMPT_TIMEOUT_SECS)),
                )
            })
            .and_then(|_| {
                wifi.ip_wait_while(
                    || wifi.wifi().is_up().map(|s| !s),
                    Some(Duration::from_secs(NETIF_UP_TIMEOUT_SECS)),
                )
            });
        match res {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                println!(
                    "[wifi] connect attempt {attempt}/2 failed ({CONNECT_ATTEMPT_TIMEOUT_SECS}s cap): {e:?}"
                );
                last_err = Some(e);
                // 使用非阻塞 disconnect，避免 BlockingWifi::disconnect(None) 在弱网下无限卡死
                let _ = wifi.wifi_mut().disconnect();
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
    }
    if let Some(e) = last_err {
        // 两次均失败：立即关闭 WiFi 射频，防止后台继续扫描空耗电池
        let _ = wifi.wifi_mut().stop();
        return Err(e.into());
    }
    Ok(wifi)
}

/// 带硬超时的断线重连（供常驻模式主循环调用）。
pub fn reconnect_bounded(wifi: &mut BlockingWifi<EspWifi<'static>>, timeout_secs: u64) -> Result<()> {
    let _ = wifi.wifi_mut().disconnect();
    wifi.wifi_mut().connect()?;
    wifi.wifi_wait_while(
        || wifi.wifi().is_connected().map(|s| !s),
        Some(Duration::from_secs(timeout_secs)),
    )?;
    wifi.ip_wait_while(
        || wifi.wifi().is_up().map(|s| !s),
        Some(Duration::from_secs(NETIF_UP_TIMEOUT_SECS)),
    )?;
    Ok(())
}

/// 配置静态 IP。原因：DHCP 分到的 192.168.31.152 与局域网另一台设备冲突
/// （对方应答 ping 但拒绝 TCP，导致设备网页无法访问）。改用固定地址绕开。
unsafe fn set_static_ip(netif: &esp_idf_svc::netif::EspNetif) -> Result<()> {
    use esp_idf_svc::handle::RawHandle as _;
    use esp_idf_svc::sys as sys;

    fn ip_u32(s: &str) -> u32 {
        // lwip: addr u32 为网络序小端存储，即最后一个八位组在最高位
        let p: Vec<u32> = s.split('.').map(|x| x.parse().expect("bad ip")).collect();
        (p[3] << 24) | (p[2] << 16) | (p[1] << 8) | p[0]
    }

    const IP: &str = "192.168.31.250";
    const GW: &str = "192.168.31.1";
    const MASK: &str = "255.255.255.0";
    const DNS_MAIN: &str = "223.5.5.5"; // 阿里 DNS
    const DNS_BACKUP: &str = "119.29.29.29"; // 腾讯 DNS

    let h = netif.handle();

    // 停 DHCP client（否则 set_ip_info 被拒绝；已停也视为成功）
    let rc = sys::esp_netif_dhcpc_stop(h);
    if rc != 0 && rc != sys::ESP_ERR_ESP_NETIF_DHCP_ALREADY_STOPPED {
        anyhow::bail!("dhcpc_stop err {rc:#x}");
    }

    let ip_info = sys::esp_netif_ip_info_t {
        ip: sys::esp_ip4_addr_t { addr: ip_u32(IP) },
        netmask: sys::esp_ip4_addr_t { addr: ip_u32(MASK) },
        gw: sys::esp_ip4_addr_t { addr: ip_u32(GW) },
    };
    let rc = sys::esp_netif_set_ip_info(h, &ip_info);
    if rc != 0 {
        anyhow::bail!("set_ip_info err {rc:#x}");
    }

    for (ty, dns_ip) in [
        (sys::esp_netif_dns_type_t_ESP_NETIF_DNS_MAIN, DNS_MAIN),
        (sys::esp_netif_dns_type_t_ESP_NETIF_DNS_BACKUP, DNS_BACKUP),
    ] {
        let mut dns = sys::esp_netif_dns_info_t::default();
        dns.ip.u_addr.ip4 = sys::esp_ip4_addr_t { addr: ip_u32(dns_ip) };
        dns.ip.type_ = 0; // IPADDR_TYPE_V4
        let rc = sys::esp_netif_set_dns_info(h, ty, &mut dns);
        if rc != 0 {
            anyhow::bail!("set_dns_info err {rc:#x}");
        }
    }
    println!("[wifi] static ip {IP} (gw {GW}, dns {DNS_MAIN})");
    Ok(())
}
