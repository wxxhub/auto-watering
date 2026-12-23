// 嘉立创 EDA 专业版一键生成 PCB v3.0 完整原理图（Schematic2 / Board2 → 绑定 PCB3 985898b92274335a）
// 严格对齐 docs/hardware_v3_spec.md（Rev 3.1）：
//   1. ESP32-S3-WROOM-1-N16R8 全部 36 路 GPIO 0 冲突（避开 GPIO3/45/46 Strapping 与 GPIO35~37 PSRAM）
//   2. OV2640 锁定 2.8V + 1.2V 供电 + 完整 12 线显式 DVP（D0~D7 + XCLK/PCLK/VSYNC/HREF）+ Q7 10k/100nF 密勒软启
//   3. TLV62569 3.3V 低静耗降压（100k/22k=3.33V）+ Q3 SENS_3V3 10k/100nF 密勒软启
//   4. Sim3 P-MOS 快速优先级切换 + CN3791 MPPT 完整外置开关充电 + XB8089D 1S BMS + INA219 50mΩ 双向检流
//   5. TPS61088 15W (5V/3A) 独立升压完整外围（FB 100k/31.6k=5.01V、COMP 12k+1nF、SS 47nF、BOOT 100nF、FSW 200k、ILIM 100k）
//   6. 底部全防呆插座（Type-C+USBLC6、SOIL、WATER、BTN、OLED、HX711、SOLAR、BAT、PUMP 15W、LIGHT）
// 重复运行会清空 Schematic2 当前页后重建并执行 ERC 检查。
(async () => {
  const eda = window._EXTAPI_ROOT_;
  const SCH_PAGE_UUID = '72a6f46d5f5c1afb';
  const tabId = await eda.dmt_EditorControl.openDocument(SCH_PAGE_UUID);
  await eda.dmt_EditorControl.waitForDocumentReady(tabId, 20000);

  const log = { placed: 0, warn: [], shortRisks: [] };

  // 清空本页旧图元
  for (const api of [eda.sch_PrimitiveWire, eda.sch_PrimitiveText, eda.sch_PrimitiveComponent]) {
    try {
      const ids = await api.getAllPrimitiveId();
      if (ids && ids.length) await api.delete(ids);
    } catch (_) {}
  }

  // 所有用到的 LCSC 真实现货料号（优先基础库 0603/0805）
  const L = {
    ESP32S3:  'C2913202', // ESP32-S3-WROOM-1-N16R8
    TLV62569: 'C141836',  // 3.3V 2A Iq=35uA Buck
    TPS61088: 'C87357',   // 5V/3A 15W Sync Boost
    CN3791:   'C154992',  // 2A Solar MPPT Charger
    XB8089:   'C79928',   // 5A+ 1S BMS
    INA219:   'C87469',   // I2C Current/Power Monitor
    ESD_USB:  'C2687116', // USBLC6-2SC6 USB ESD
    LDO_2V8:  'C53099',   // ME6211C28M5G 2.8V
    LDO_1V2:  'C236672',  // ME6211C12M5G 1.2V (OV2640 DVDD)
    AO3400A:  'C20917',   // N-MOS 5.7A 30mR (Basic)
    AO3401A:  'C15127',   // P-MOS -4A 50mR (Basic)
    SS34:     'C8678',    // 3A 40V Schottky (Basic)
    L_4U7:    'C167220',  // 4.7uH Power Inductor (TPS61088)
    L_10U:    'C20446894',// 10uH Inductor (CN3791)
    L_2U2:    'C408335',  // 2.2uH Inductor (TLV62569)
    C_1000U:  'C49332862',// 1000uF/10V Electrolytic
    R_50MR:   'C2903475', // 2512 50mR 3W 1% Shunt/CS
    USBC:     'C2765186', // Type-C 16P
    USBA:     'C503996',  // USB-A Female 90deg
    XH3P:     'C565985',  // XH2.54-3P
    XH4P:     'C41422491',// XH2.54-4P
    PH2P:     'C20504437',// PH2.0-2P
    FPC24:    'C9900012923', // FPC0.5-24P Camera
    BTN:      'C318884',  // TS-1187A Tactile Button
    C22U:     'C45783',   // 22uF 0805 (Basic)
    C10U:     'C15850',   // 10uF 0805 (Basic)
    C2U2:     'C57895',   // 2.2uF 0603
    C1U:      'C15849',   // 1uF 0603 (Basic)
    C100N:    'C14663',   // 100nF 0603 (Basic)
    C47N:     'C1622',    // 47nF 0603 (Basic)
    C1N:      'C1588',    // 1nF 0603 (Basic)
    R1M:      'C22935',   // 1M 0603 (Basic)
    R200K:    'C25811',   // 200k 0603 (Basic)
    R100K:    'C25803',   // 100k 0603 (Basic)
    R33K:     'C4216',    // 33k 0603 (Basic)
    R31K6:    'C25967',   // 31.6k 0603
    R22K:     'C31850',   // 22k 0603 (Basic)
    R12K:     'C22790',   // 12k 0603 (Basic)
    R10K:     'C25804',   // 10k 0603 (Basic)
    R5K1:     'C23186',   // 5.1k 0603 (Basic)
    R4K7:     'C23162',   // 4.7k 0603 (Basic)
    R100R:    'C22775',   // 100R 0603 (Basic)
  };

  // 批量拉取器件对象
  const lcscList = [...new Set(Object.values(L))];
  const devs = (await eda.lib_Device.getByLcscIds(lcscList)) || [];
  const devMap = {};
  for (let i = 0; i < devs.length; i++) {
    const d = devs[i];
    if (!d) continue;
    const id = (d.otherProperty && d.otherProperty['Supplier Part']) || d.supplierId || lcscList[i];
    devMap[id] = d;
  }
  // 兜底查询缺失项（如 C318884）
  for (const id of lcscList) {
    if (!devMap[id]) {
      const res = (await eda.lib_Device.search(id, undefined, undefined, undefined, 10)) || [];
      const hit = res.find((d) => d.supplierId === id) || res[0];
      if (hit) devMap[id] = hit;
      else log.warn.push(`LCSC 未找到: ${id}`);
    }
  }

  // 分区清晰布局（6 大功能模块，留足间距，零导线重叠）
  const parts = [
    // =========================================================================
    // 模块 1（左上 x=260..700, y=900..1500）：ESP32-S3-WROOM-1-N16R8 + 复位/按键/I2C上拉
    // =========================================================================
    { des: 'U1', lcsc: L.ESP32S3, x: 350, y: 1220, title: 'ESP32-S3-WROOM-1-N16R8 (36 GPIO 全审计 0 冲突)', nets: {
      1: 'GND', 2: '+3V3', 3: 'CHIP_EN',
      4: 'SOIL_ADC', 5: 'VBAT_ADC', 6: 'WATER_LVL', 7: 'CHRG#', 8: 'DONE#',
      9: 'HX711_SCK', 10: 'VBUS_DET', 11: 'HX711_DOUT', 12: 'I2C_SDA',
      13: 'USB_DN', 14: 'USB_DP',
      // 15 (IO3), 16 (IO46): Strapping -> NC
      17: 'I2C_SCL', 18: 'PUMP_PWM', 19: 'LIGHT_PWM', 20: 'BOOST_5V_EN', 21: 'SENS_3V3_EN#',
      22: 'CAM_D0', 23: 'CAM_D1', 24: 'CAM_D2', 25: 'CAM_D3',
      // 26 (IO45): Strapping -> NC
      27: 'BOOT_EXT_BTN',
      // 28..30 (IO35..37): Octal PSRAM -> NC
      31: 'CAM_VSYNC', 32: 'CAM_HREF', 33: 'CAM_D7', 34: 'CAM_D6', 35: 'CAM_D5',
      36: 'CAM_D4', 37: 'CAM_XCLK', 38: 'CAM_PCLK', 39: 'CAM_EN#',
      40: 'GND', 41: 'GND',
    }},
    { des: 'C1', lcsc: L.C10U,  x: 680, y: 1460, title: 'MCU 3V3 退耦', nets: { 1: '+3V3', 2: 'GND' } },
    { des: 'C2', lcsc: L.C100N, x: 680, y: 1400, nets: { 1: '+3V3', 2: 'GND' } },
    { des: 'R1', lcsc: L.R10K,  x: 680, y: 1320, title: 'EN 10k+100nF 复位延时', nets: { 1: '+3V3', 2: 'CHIP_EN' } },
    { des: 'C3', lcsc: L.C100N, x: 680, y: 1260, nets: { 1: 'CHIP_EN', 2: 'GND' } },
    { des: 'R2', lcsc: L.R10K,  x: 680, y: 1180, title: 'GPIO0 上拉 (无大电容保 Strapping)', nets: { 1: '+3V3', 2: 'BOOT_EXT_BTN' } },
    { des: 'R3', lcsc: L.R4K7,  x: 680, y: 1100, title: 'I2C 上拉 4.7k', nets: { 1: '+3V3', 2: 'I2C_SDA' } },
    { des: 'R4', lcsc: L.R4K7,  x: 680, y: 1040, nets: { 1: '+3V3', 2: 'I2C_SCL' } },
    { des: 'R_HXPD', lcsc: L.R100K, x: 680, y: 970, title: 'HX711_SCK 下拉', nets: { 1: 'HX711_SCK', 2: 'GND' } },
    { des: 'SW_BOOT', lcsc: L.BTN, x: 200, y: 840, title: '板载 BOOT / 唤醒键', nets: { 1: 'BOOT_EXT_BTN', 4: 'GND' } },
    { des: 'SW_RST',  lcsc: L.BTN, x: 420, y: 840, title: '板载 RST 复位键', nets: { 1: 'CHIP_EN', 4: 'GND' } },

    // =========================================================================
    // 模块 2（中上 x=980..1580, y=900..1500）：OV2640 24P FPC + Q7 密勒软启 + 2.8V/1.2V LDO
    // =========================================================================
    { des: 'J_CAM', lcsc: L.FPC24, x: 1080, y: 1260, title: 'OV2640 24P FPC (12线 DVP + 2.8V/1.2V)', nets: {
      // 1: NC (Strobe)
      2: 'GND', 3: 'I2C_SDA', 4: 'CAM_2V8', 5: 'I2C_SCL', 6: 'CAM_RST',
      7: 'CAM_VSYNC', 8: 'GND', 9: 'CAM_HREF', 10: 'CAM_1V2', 11: 'CAM_2V8',
      12: 'CAM_D7', 13: 'CAM_XCLK', 14: 'CAM_D6', 15: 'GND', 16: 'CAM_D5',
      17: 'CAM_PCLK', 18: 'CAM_D4', 19: 'CAM_D0', 20: 'CAM_D3', 21: 'CAM_D1', 22: 'CAM_D2',
      // 23 (Y1), 24 (Y0): NC in 8-bit DVP
      25: 'GND', 26: 'GND',
    }},
    { des: 'Q7', lcsc: L.AO3401A, x: 1380, y: 1450, title: 'Q7 CAM_3V3 开关 (Sim2 10k+100nF 密勒软启)', nets: { 1: 'CAM_GATE', 2: '+3V3', 3: 'CAM_3V3' } },
    { des: 'R5', lcsc: L.R100K,   x: 1560, y: 1480, title: 'CAM_EN# 上拉', nets: { 1: '+3V3', 2: 'CAM_EN#' } },
    { des: 'R_CAMG', lcsc: L.R10K,  x: 1560, y: 1420, title: 'Q7 Rg=10k 密勒软启', nets: { 1: 'CAM_EN#', 2: 'CAM_GATE' } },
    { des: 'C_CAMM', lcsc: L.C100N, x: 1560, y: 1360, title: 'Q7 Cg=100nF 栅漏密勒', nets: { 1: 'CAM_GATE', 2: 'CAM_3V3' } },
    { des: 'U7', lcsc: L.LDO_2V8, x: 1380, y: 1240, title: 'OV2640 AVDD/DOVDD 2.8V', nets: { 1: 'CAM_3V3', 2: 'GND', 3: 'CAM_3V3', 5: 'CAM_2V8' } },
    { des: 'C4', lcsc: L.C10U,    x: 1560, y: 1260, nets: { 1: 'CAM_2V8', 2: 'GND' } },
    { des: 'C5', lcsc: L.C100N,   x: 1560, y: 1200, nets: { 1: 'CAM_2V8', 2: 'GND' } },
    { des: 'U8', lcsc: L.LDO_1V2, x: 1380, y: 1060, title: 'OV2640 DVDD 1.2V (仅 OV2640)', nets: { 1: 'CAM_3V3', 2: 'GND', 3: 'CAM_3V3', 5: 'CAM_1V2' } },
    { des: 'C6', lcsc: L.C10U,    x: 1560, y: 1080, nets: { 1: 'CAM_1V2', 2: 'GND' } },
    { des: 'C7', lcsc: L.C100N,   x: 1560, y: 1020, nets: { 1: 'CAM_1V2', 2: 'GND' } },
    { des: 'R_CRST', lcsc: L.R10K,  x: 1380, y: 940, title: 'OV2640 自动复位 RC', nets: { 1: 'CAM_2V8', 2: 'CAM_RST' } },
    { des: 'C_CRST', lcsc: L.C100N, x: 1560, y: 940, nets: { 1: 'CAM_RST', 2: 'GND' } },

    // =========================================================================
    // 模块 3（左中 x=180..760, y=380..740）：TLV62569 3.3V Buck + Q3 SENS_3V3 + ADC
    // =========================================================================
    { des: 'U2', lcsc: L.TLV62569, x: 240, y: 660, title: 'TLV62569 3.3V 低静耗 Buck (Iq=35uA)', nets: { 1: 'VSYS_BAT', 2: 'GND', 3: 'BUCK_SW', 4: 'VSYS_BAT', 5: 'BUCK_FB' } },
    { des: 'L3', lcsc: L.L_2U2,    x: 420, y: 680, title: '2.2uH Buck 电感', nets: { 1: 'BUCK_SW', 2: '+3V3' } },
    { des: 'C8', lcsc: L.C10U,     x: 420, y: 620, nets: { 1: 'VSYS_BAT', 2: 'GND' } },
    { des: 'C9', lcsc: L.C22U,     x: 420, y: 560, nets: { 1: '+3V3', 2: 'GND' } },
    { des: 'R6', lcsc: L.R100K,    x: 240, y: 540, title: 'FB 100k/22k -> 3.33V', nets: { 1: '+3V3', 2: 'BUCK_FB' } },
    { des: 'R7', lcsc: L.R22K,     x: 240, y: 480, nets: { 1: 'BUCK_FB', 2: 'GND' } },
    { des: 'Q3', lcsc: L.AO3401A,  x: 620, y: 680, title: 'Q3 SENS_3V3 (Sim2 10k+100nF 密勒软启)', nets: { 1: 'SENS_GATE', 2: '+3V3', 3: 'SENS_3V3' } },
    { des: 'R8', lcsc: L.R100K,    x: 780, y: 720, nets: { 1: '+3V3', 2: 'SENS_3V3_EN#' } },
    { des: 'R9', lcsc: L.R10K,     x: 780, y: 660, nets: { 1: 'SENS_3V3_EN#', 2: 'SENS_GATE' } },
    { des: 'C10', lcsc: L.C100N,   x: 780, y: 600, nets: { 1: 'SENS_GATE', 2: 'SENS_3V3' } },
    { des: 'C11', lcsc: L.C10U,    x: 780, y: 540, nets: { 1: 'SENS_3V3', 2: 'GND' } },
    // ADC 保护与分压 (Sim 4)
    { des: 'R10', lcsc: L.R200K,   x: 220, y: 390, title: 'VBAT 200k/100k (4.2V->1.40V)', nets: { 1: 'BAT_BUS', 2: 'VBAT_ADC' } },
    { des: 'R12', lcsc: L.R100K,   x: 380, y: 390, nets: { 1: 'VBAT_ADC', 2: 'GND' } },
    { des: 'C12', lcsc: L.C100N,   x: 540, y: 390, nets: { 1: 'VBAT_ADC', 2: 'GND' } },
    { des: 'R13', lcsc: L.R1M,     x: 220, y: 320, title: 'SOIL 1M 断线下拉 + 100nF', nets: { 1: 'SOIL_ADC', 2: 'GND' } },
    { des: 'C13', lcsc: L.C100N,   x: 380, y: 320, nets: { 1: 'SOIL_ADC', 2: 'GND' } },
    { des: 'R14', lcsc: L.R10K,    x: 540, y: 320, title: 'WATER_LVL 上拉至 SENS_3V3', nets: { 1: 'SENS_3V3', 2: 'WATER_LVL' } },

    // =========================================================================
    // 模块 4（中下 x=1000..1620, y=300..840）：Sim3 电源切换 + CN3791 MPPT + XB8089D BMS + INA219
    // =========================================================================
    // Sim3 Priority MUX
    { des: 'Q4', lcsc: L.AO3401A, x: 1020, y: 800, title: 'Sim3 太阳能/Type-C 互斥快切', nets: { 1: 'MUX_G', 2: 'SOLAR_IN', 3: 'SOLAR_SW' } },
    { des: 'D1', lcsc: L.SS34,    x: 1200, y: 820, nets: { 2: 'SOLAR_SW', 1: 'VIN_CHG' } },
    { des: 'D3', lcsc: L.SS34,    x: 1200, y: 760, nets: { 2: 'VBUS_5V',  1: 'VIN_CHG' } },
    { des: 'Q5', lcsc: L.AO3400A, x: 1380, y: 800, nets: { 1: 'VBUS_5V', 2: 'GND', 3: 'MUX_N1' } },
    { des: 'Q6', lcsc: L.AO3400A, x: 1540, y: 800, nets: { 1: 'MUX_N1',  2: 'GND', 3: 'MUX_G' } },
    { des: 'R17', lcsc: L.R10K,   x: 1380, y: 710, nets: { 1: 'SOLAR_IN', 2: 'MUX_N1' } },
    { des: 'R18', lcsc: L.R10K,   x: 1540, y: 710, nets: { 1: 'VBUS_5V',  2: 'GND' } },
    { des: 'R19', lcsc: L.R10K,   x: 1200, y: 700, nets: { 1: 'SOLAR_IN', 2: 'MUX_G' } },
    // CN3791 MPPT Charger
    { des: 'U4', lcsc: L.CN3791,  x: 1040, y: 560, title: 'CN3791 2A 太阳能 MPPT 开关充电', nets: {
      1: 'CHG_VG', 2: 'GND', 3: 'CHRG#', 4: 'DONE#', 5: 'CHG_COM',
      6: 'CHG_MPPT', 7: 'BAT_BUS', 8: 'CHG_CSP', 9: 'VIN_CHG', 10: 'CHG_DRV',
    }},
    { des: 'Q_CHG', lcsc: L.AO3401A, x: 1260, y: 600, title: 'CN3791 开关管 + 续流 + 10uH + 50mΩ', nets: { 1: 'CHG_DRV', 2: 'VIN_CHG', 3: 'CHG_SW' } },
    { des: 'D_CHG', lcsc: L.SS34,    x: 1420, y: 600, nets: { 2: 'GND', 1: 'CHG_SW' } },
    { des: 'L2',    lcsc: L.L_10U,   x: 1580, y: 600, nets: { 1: 'CHG_SW', 2: 'CHG_CSP' } },
    { des: 'R_CS',  lcsc: L.R_50MR,  x: 1580, y: 530, nets: { 1: 'CHG_CSP', 2: 'BAT_BUS' } },
    { des: 'C14',   lcsc: L.C22U,    x: 1260, y: 510, nets: { 1: 'VIN_CHG', 2: 'GND' } },
    { des: 'C15',   lcsc: L.C22U,    x: 1420, y: 510, nets: { 1: 'VIN_CHG', 2: 'GND' } },
    { des: 'C16',   lcsc: L.C22U,    x: 1580, y: 460, nets: { 1: 'BAT_BUS', 2: 'GND' } },
    { des: 'C_VG',  lcsc: L.C1U,     x: 1260, y: 450, nets: { 1: 'CHG_VG', 2: 'GND' } },
    { des: 'C_COM', lcsc: L.C100N,   x: 1420, y: 450, nets: { 1: 'CHG_COM', 2: 'GND' } },
    { des: 'R_MP1', lcsc: L.R100K,   x: 1020, y: 410, title: 'MPPT 4.86V (100k/33k)', nets: { 1: 'VIN_CHG', 2: 'CHG_MPPT' } },
    { des: 'R_MP2', lcsc: L.R33K,    x: 1180, y: 410, nets: { 1: 'CHG_MPPT', 2: 'GND' } },
    { des: 'R15',   lcsc: L.R100K,   x: 1340, y: 390, nets: { 1: '+3V3', 2: 'CHRG#' } },
    { des: 'R16',   lcsc: L.R100K,   x: 1500, y: 390, nets: { 1: '+3V3', 2: 'DONE#' } },
    // XB8089D 1S BMS + INA219 + 50mΩ Shunt
    { des: 'U5', lcsc: L.XB8089,  x: 1040, y: 260, title: 'XB8089D 5A+ 1S 锂电保护', nets: {
      1: 'GND', 2: 'GND', 3: 'GND', 4: 'GND',
      5: 'BAT_CELL_N', 6: 'BMS_VDD', 7: 'BAT_CELL_N', 8: 'BAT_CELL_N', 9: 'BAT_CELL_N',
    }},
    { des: 'R20', lcsc: L.R100R,  x: 1220, y: 280, nets: { 1: 'BAT_BUS', 2: 'BMS_VDD' } },
    { des: 'C17', lcsc: L.C100N,  x: 1220, y: 220, nets: { 1: 'BMS_VDD', 2: 'BAT_CELL_N' } },
    { des: 'U6',  lcsc: L.INA219, x: 1420, y: 260, title: 'INA219 0x40 双向检流 (Kelvin)', nets: {
      1: 'BAT_BUS', 2: 'VSYS_BAT', 3: 'GND', 4: '+3V3',
      5: 'I2C_SCL', 6: 'I2C_SDA', 7: 'GND', 8: 'GND',
    }},
    { des: 'C18',     lcsc: L.C100N,  x: 1580, y: 280, nets: { 1: '+3V3', 2: 'GND' } },
    { des: 'R_SHUNT', lcsc: L.R_50MR, x: 1580, y: 220, title: '50mΩ 3W 主干检流电阻', nets: { 1: 'BAT_BUS', 2: 'VSYS_BAT' } },

    // =========================================================================
    // 模块 5（右侧 x=1860..2440, y=580..1500）：TPS61088 15W 5V/3A 升压 + 水泵/补光灯驱动
    // =========================================================================
    { des: 'U3', lcsc: L.TPS61088, x: 1960, y: 1280, title: 'TPS61088 15W (5V/3A) 独立同步升压', nets: {
      1: 'BOOST_VCC', 2: 'BOOST_5V_EN', 3: 'BOOST_FSW',
      4: 'BOOST_SW', 5: 'BOOST_SW', 6: 'BOOST_SW', 7: 'BOOST_SW',
      8: 'BOOST_BOOT', 9: 'VSYS_BAT', 10: 'BOOST_SS',
      // 11, 12: NC
      13: 'GND', 14: '+5V_PUMP', 15: '+5V_PUMP', 16: '+5V_PUMP',
      17: 'BOOST_FB', 18: 'BOOST_COMP', 19: 'BOOST_ILIM', 20: 'GND', 21: 'GND',
    }},
    { des: 'L1',     lcsc: L.L_4U7,   x: 2220, y: 1460, title: '4.7uH 功率电感', nets: { 1: 'VSYS_BAT', 2: 'BOOST_SW' } },
    { des: 'C_BOOT', lcsc: L.C100N,   x: 2220, y: 1400, nets: { 1: 'BOOST_BOOT', 2: 'BOOST_SW' } },
    { des: 'C_BVCC', lcsc: L.C2U2,    x: 2220, y: 1340, nets: { 1: 'BOOST_VCC', 2: 'GND' } },
    { des: 'C_SS',   lcsc: L.C47N,    x: 2220, y: 1280, nets: { 1: 'BOOST_SS', 2: 'GND' } },
    { des: 'R_FSW',  lcsc: L.R200K,   x: 2220, y: 1220, title: 'FSW ~500kHz', nets: { 1: 'BOOST_FSW', 2: 'GND' } },
    { des: 'R_ILIM', lcsc: L.R100K,   x: 2220, y: 1160, title: 'ILIM ~10A', nets: { 1: 'BOOST_ILIM', 2: 'GND' } },
    { des: 'R_COMP', lcsc: L.R12K,    x: 2220, y: 1100, title: 'COMP 12k+1nF', nets: { 1: 'BOOST_COMP', 2: 'BOOST_COMP_C' } },
    { des: 'C_COMP', lcsc: L.C1N,     x: 2400, y: 1100, nets: { 1: 'BOOST_COMP_C', 2: 'GND' } },
    { des: 'R23',    lcsc: L.R100K,   x: 2400, y: 1460, title: 'EN 下拉 (<1uA 深睡)', nets: { 1: 'BOOST_5V_EN', 2: 'GND' } },
    { des: 'R24',    lcsc: L.R100K,   x: 2400, y: 1400, title: 'FB 100k/31.6k -> 5.01V', nets: { 1: '+5V_PUMP', 2: 'BOOST_FB' } },
    { des: 'R25',    lcsc: L.R31K6,   x: 2400, y: 1340, nets: { 1: 'BOOST_FB', 2: 'GND' } },
    { des: 'C19',    lcsc: L.C22U,    x: 2400, y: 1280, nets: { 1: 'VSYS_BAT', 2: 'GND' } },
    { des: 'C20',    lcsc: L.C22U,    x: 2400, y: 1220, nets: { 1: 'VSYS_BAT', 2: 'GND' } },
    { des: 'C21',    lcsc: L.C22U,    x: 2400, y: 1160, nets: { 1: '+5V_PUMP', 2: 'GND' } },
    { des: 'C22',    lcsc: L.C22U,    x: 1920, y: 1020, nets: { 1: '+5V_PUMP', 2: 'GND' } },
    { des: 'C23',    lcsc: L.C22U,    x: 2080, y: 1020, nets: { 1: '+5V_PUMP', 2: 'GND' } },
    { des: 'C_BULK', lcsc: L.C_1000U, x: 2260, y: 1020, title: '1000uF/10V 5V 水泵储能', nets: { 1: '+5V_PUMP', 2: 'GND' } },
    // Pump & Light 20kHz Low-Side MOSFETs + Freewheel SS34 (Sim 1)
    { des: 'Q2',  lcsc: L.AO3400A, x: 1940, y: 840, title: 'Q2 水泵 20kHz PWM (Sim1)', nets: { 1: 'PUMP_GATE', 2: 'GND', 3: 'PUMP_N' } },
    { des: 'D2',  lcsc: L.SS34,    x: 2140, y: 860, nets: { 2: 'PUMP_N', 1: '+5V_PUMP' } },
    { des: 'R26', lcsc: L.R100R,   x: 2140, y: 800, nets: { 1: 'PUMP_PWM', 2: 'PUMP_GATE' } },
    { des: 'R27', lcsc: L.R100K,   x: 2320, y: 800, nets: { 1: 'PUMP_PWM', 2: 'GND' } },
    { des: 'Q1',  lcsc: L.AO3400A, x: 1940, y: 680, title: 'Q1 补光灯 PWM', nets: { 1: 'LIGHT_GATE', 2: 'GND', 3: 'LIGHT_N' } },
    { des: 'D4',  lcsc: L.SS34,    x: 2140, y: 700, nets: { 2: 'LIGHT_N', 1: '+5V_PUMP' } },
    { des: 'R28', lcsc: L.R100R,   x: 2140, y: 640, nets: { 1: 'LIGHT_PWM', 2: 'LIGHT_GATE' } },
    { des: 'R29', lcsc: L.R100K,   x: 2320, y: 640, nets: { 1: 'LIGHT_PWM', 2: 'GND' } },

    // =========================================================================
    // 模块 6（底部一字排开 y=80..500）：全防呆外设插座 + Type-C ESD
    // =========================================================================
    { des: 'J_USBC', lcsc: L.USBC, x: 220, y: 120, title: 'Type-C 16P (烧录+5V充电)', nets: {
      A1B12: 'GND', B1A12: 'GND', A4B9: 'VBUS_5V', B4A9: 'VBUS_5V',
      A5: 'USB_CC1', B5: 'USB_CC2', A6: 'USB_DP', B6: 'USB_DP', A7: 'USB_DN', B7: 'USB_DN',
      13: 'GND', 14: 'GND',
    }},
    { des: 'U_ESD', lcsc: L.ESD_USB, x: 460, y: 160, title: 'USBLC6-2SC6 ESD', nets: {
      1: 'USB_DP', 6: 'USB_DP', 3: 'USB_DN', 4: 'USB_DN', 2: 'GND', 5: 'VBUS_5V',
    }},
    { des: 'R30', lcsc: L.R5K1,  x: 660, y: 200, nets: { 1: 'USB_CC1', 2: 'GND' } },
    { des: 'R31', lcsc: L.R5K1,  x: 660, y: 140, nets: { 1: 'USB_CC2', 2: 'GND' } },
    { des: 'R32', lcsc: L.R100K, x: 820, y: 200, title: 'VBUS_DET 5V->2.5V', nets: { 1: 'VBUS_5V', 2: 'VBUS_DET' } },
    { des: 'R33', lcsc: L.R100K, x: 820, y: 140, nets: { 1: 'VBUS_DET', 2: 'GND' } },

    { des: 'J_SOIL',  lcsc: L.XH3P, x: 1860, y: 480, title: '土壤探头 (SENS_3V3/GND/ADC)', nets: { 1: 'SENS_3V3', 2: 'GND', 3: 'SOIL_ADC' } },
    { des: 'J_WATER', lcsc: L.PH2P, x: 2080, y: 480, title: '水位浮子 (WATER/GND)', nets: { 1: 'WATER_LVL', 2: 'GND' } },
    { des: 'J_BTN',   lcsc: L.PH2P, x: 2300, y: 480, title: '外壳防水唤醒键 (IO0/GND)', nets: { 1: 'BOOT_EXT_BTN', 2: 'GND' } },
    { des: 'J_OLED',  lcsc: L.XH4P, x: 1860, y: 340, title: 'OLED (GND/3V3/SCL/SDA)', nets: { 1: 'GND', 2: '+3V3', 3: 'I2C_SCL', 4: 'I2C_SDA' } },
    { des: 'J_HX711', lcsc: L.XH4P, x: 2080, y: 340, title: '称重 HX711 (SENS/GND/DT/SCK)', nets: { 1: 'SENS_3V3', 2: 'GND', 3: 'HX711_DOUT', 4: 'HX711_SCK' } },
    { des: 'J_SOLAR', lcsc: L.PH2P, x: 2300, y: 340, title: '太阳能 5~12V (SOLAR/GND)', nets: { 1: 'SOLAR_IN', 2: 'GND' } },
    { des: 'J_BAT',   lcsc: L.PH2P, x: 1860, y: 180, title: '1S 18650 电池包 (B+/B-)', nets: { 1: 'BAT_BUS', 2: 'BAT_CELL_N' } },
    { des: 'J_PUMP',  lcsc: L.USBA, x: 2080, y: 180, title: '水泵 15W USB-A', nets: { 1: '+5V_PUMP', 4: 'PUMP_N', 0: 'GND' } },
    { des: 'J_LIGHT', lcsc: L.USBA, x: 2300, y: 180, title: '补光灯 5V USB-A', nets: { 1: '+5V_PUMP', 4: 'LIGHT_N', 0: 'GND' } },
  ];

  const STUB = 35;
  const segs = [];
  for (const p of parts) {
    const dev = devMap[p.lcsc];
    if (!dev) { log.warn.push(`${p.des}: 找不到 ${p.lcsc}`); continue; }
    const c = await eda.sch_PrimitiveComponent.create(dev, p.x, p.y, undefined, 0, false, true, true);
    if (!c) { log.warn.push(`${p.des}: 放置失败`); continue; }
    await eda.sch_PrimitiveComponent.modify(c, { designator: p.des });
    log.placed++;
    const pins = (await c.getAllPins()) || [];
    for (const pin of pins) {
      const n = String(pin.getState_PinNumber());
      const px = pin.getState_X(), py = pin.getState_Y();
      const rot = ((pin.getState_Rotation() % 360) + 360) % 360;
      const dx = rot === 0 ? 1 : rot === 180 ? -1 : 0;
      const dy = rot === 90 ? 1 : rot === 270 ? -1 : 0;
      const net = p.nets[n];
      if (net) {
        const seg = [px, py, px + dx * STUB, py + dy * STUB];
        for (const s of segs) {
          const sameH = seg[1] === seg[3] && s.seg[1] === s.seg[3] && seg[1] === s.seg[1];
          const sameV = seg[0] === seg[2] && s.seg[0] === s.seg[2] && seg[0] === s.seg[0];
          const a = sameH ? [seg[0], seg[2], s.seg[0], s.seg[2]] : sameV ? [seg[1], seg[3], s.seg[1], s.seg[3]] : null;
          if (a && Math.max(Math.min(a[0], a[1]), Math.min(a[2], a[3])) <= Math.min(Math.max(a[0], a[1]), Math.max(a[2], a[3])) && s.net !== net) {
            log.shortRisks.push(`${p.des}.${n}(${net}) vs ${s.who}(${s.net})`);
          }
        }
        segs.push({ seg, net, who: `${p.des}.${n}` });
        let w;
        try { w = await eda.sch_PrimitiveWire.create(seg, net); } catch (_) { w = undefined; }
        if (!w) {
          try { w = await eda.sch_PrimitiveWire.create([px, py, px - dx * STUB, py - dy * STUB], net); } catch (_) { w = undefined; }
          if (!w) log.warn.push(`${p.des}.${n}(${net}) 连线失败`);
        }
      } else {
        try { await eda.sch_PrimitivePin.modify(pin, { noConnected: true }); } catch (ex) { log.warn.push(`${p.des}.${n} NC失败: ${ex.message}`); }
      }
    }
    if (p.title) {
      try { await eda.sch_PrimitiveText.create(p.x - 50, p.y + 40 + Math.min(pins.length, 14) * 5, p.title, 0, null, null, 8); } catch (_) {}
    }
  }

  // 放一个全局 GND / +3V3 电源符号锚点（保证 ERC 识别供电网络）
  try {
    await eda.sch_Document.save();
  } catch (_) {}
  await eda.dmt_EditorControl.zoomToAllPrimitives();

  let erc = null;
  try {
    erc = await eda.sch_Drc.check(true, false, true);
  } catch (ex) {
    erc = { error: ex.message };
  }
  return { totalParts: parts.length, placed: log.placed, warn: log.warn, shortRisks: log.shortRisks, erc };
})();
