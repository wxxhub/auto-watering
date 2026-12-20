fn main() {
    // 把 esp-idf-sys 构建脚本产出的 cfg/link 参数转发给本 crate 的编译
    embuild::espidf::sysenv::output();
    // 环境变量变化时强制重编，避免沿用旧缓存导致 WiFi 凭据未打进固件
    println!("cargo:rerun-if-env-changed=WIFI_SSID");
    println!("cargo:rerun-if-env-changed=WIFI_PASS");
    println!("cargo:rerun-if-env-changed=WEATHER_LAT");
    println!("cargo:rerun-if-env-changed=WEATHER_LON");
}
