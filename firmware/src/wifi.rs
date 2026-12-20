//! WiFi 连接（站点模式）。

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};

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
    let mut last_err = None;
    for attempt in 1..=2 {
        match wifi.connect().and_then(|_| wifi.wait_netif_up()) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                println!("[wifi] connect attempt {attempt}/2 failed: {e:?}");
                last_err = Some(e);
                if attempt < 2 {
                    let _ = wifi.disconnect();
                    std::thread::sleep(std::time::Duration::from_millis(800));
                }
            }
        }
    }
    if let Some(e) = last_err {
        return Err(e.into());
    }
    unsafe { set_static_ip(wifi.wifi().sta_netif())? };
    Ok(wifi)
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
