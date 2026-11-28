// 在嘉立创EDA专业版网页编辑器中运行（当前标签页需为目标原理图页）。
// 依据 pcb_netlist.json v2.7（嘉立创基础库 SMT 版） 自动放置器件、给每个用到的引脚拉一段带网络名的导线、
// 未用引脚打“非连接”标记，并标注 ESP32 引脚功能。重复运行会先清空本页。
(async () => {
  const eda = window._EXTAPI_ROOT_;
  const log = { parts: [], warn: [] };

  // ---- 清空本页 ----
  for (const api of [eda.sch_PrimitiveWire, eda.sch_PrimitiveText, eda.sch_PrimitiveComponent]) {
    const ids = await api.getAllPrimitiveId();
    if (ids && ids.length) await api.delete(ids);
  }

  const L = ['EN', 'VP/IO36', 'VN/IO39', 'IO34', 'IO35', 'IO32', 'IO33', 'IO25', 'IO26', 'IO27', 'IO14', 'IO12', 'IO13', 'GND', 'VIN'];
  const R = ['IO23', 'IO22/SCL', 'TX0', 'RX0', 'IO21/SDA', 'IO19', 'IO18', 'IO5', 'TX2/IO17', 'RX2/IO16', 'IO4', 'IO2', 'IO15', 'GND', '3V3'];

  const parts = [
    { des: 'U1A', q: 'PM2.54-1x15', lcsc: 'C54803365', x: 200, y: 400, labels: L, title: 'ESP32 DOIT V1 左排（天线朝上）',
      nets: { 2: 'EXP_IO36', 3: 'BAT_SENSE', 4: 'EXP_IO34', 5: 'EXP_IO35', 6: 'EXP_IO32', 7: 'SOIL_ADC', 8: 'WATER_LEVEL', 9: 'PUMP_CTRL', 10: 'LAMP_PWM', 11: 'EXP_IO14', 12: 'EXP_IO12', 13: 'EXP_IO13', 14: 'GND', 15: '+5V' } },
    { des: 'U1B', q: 'PM2.54-1x15', lcsc: 'C54803365', x: 520, y: 400, labels: R, title: 'ESP32 DOIT V1 右排',
      nets: { 1: 'EXP_IO23', 2: 'I2C_SCL', 5: 'I2C_SDA', 6: 'EXP_IO19', 7: 'EXP_IO18', 8: 'EXP_IO5', 9: 'EXP_IO17', 10: 'EXP_IO16', 11: 'EXP_IO4', 12: 'EXP_IO2', 13: 'EXP_IO15', 14: 'GND', 15: '+3V3' } },
    { des: 'J1', q: 'PZ254V-11-03P', lcsc: 'C2937625', x: 820, y: 640, title: '土壤 3V3/GND/AOUT', nets: { 1: '+3V3', 2: 'GND', 3: 'SOIL_ADC' } },
    { des: 'J2', q: 'PZ254V-11-02P', lcsc: 'C492401', x: 820, y: 540, title: '水位浮子 SIG/GND', nets: { 1: 'WATER_LEVEL', 2: 'GND' } },
    { des: 'J3', q: 'PZ254V-11-04P', lcsc: 'C2691448', x: 820, y: 430, title: 'OLED（接线到盖子）GND/VCC/SCL/SDA', nets: { 1: 'GND', 2: '+3V3', 3: 'I2C_SCL', 4: 'I2C_SDA' } },
    { des: 'J4', q: 'PZ254V-11-03P', lcsc: 'C2937625', x: 820, y: 310, title: '【备份】继电器 VCC/GND/IN', nets: { 1: '+5V', 2: 'GND', 3: 'PUMP_CTRL' } },
    { des: 'J6', q: 'PZ254V-11-02P', lcsc: 'C492401', x: 820, y: 200, title: '电池采样 BAT+/GND', nets: { 1: 'BAT_IN', 2: 'GND' } },
    { des: 'J5', q: 'KF301-5.0-2P', lcsc: 'C474881', x: 1080, y: 640, title: '5V 输入（UPS OUT）', nets: { 1: '+5V', 2: 'GND' } },
    { des: 'J7', q: 'KF301-5.0-2P', lcsc: 'C474881', x: 1080, y: 540, title: '【备份】继电器触点 COM(GND)/NO', nets: { 1: 'GND', 2: 'PUMP_N' } },
    { des: 'C2', q: 'CL21A226MAQNNNE', lcsc: 'C45783', x: 1080, y: 460, title: '5V 储能 22uF x3', nets: { 1: '+5V', 2: 'GND' } },
    { des: 'C3', q: 'CL21A226MAQNNNE', lcsc: 'C45783', x: 1080, y: 410, nets: { 1: '+5V', 2: 'GND' } },
    { des: 'C4', q: 'CL21A226MAQNNNE', lcsc: 'C45783', x: 1080, y: 360, nets: { 1: '+5V', 2: 'GND' } },
    { des: 'R1', q: '0805W8F1003T5E', lcsc: 'C149504', x: 1060, y: 300, title: '电池分压 100k+100k', nets: { 1: 'BAT_IN', 2: 'BAT_SENSE' } },
    { des: 'R2', q: '0805W8F1003T5E', lcsc: 'C149504', x: 1060, y: 200, nets: { 1: 'BAT_SENSE', 2: 'GND' } },
    { des: 'C1', q: 'CC0805KRX7R9BB104', lcsc: 'C49678', x: 1060, y: 100, nets: { 1: 'BAT_SENSE', 2: 'GND' } },
    // 备用焊位：不进 BOM（addIntoBom=false），默认不焊
    { des: 'R3', q: '0805W8F1002T5E_C17414', lcsc: 'C17414', x: 250, y: 720, bom: false, title: '【备用·默认不焊】水位上拉 10k', nets: { 1: 'WATER_LEVEL', 2: '+3V3' } },
    { des: 'R4', q: '0805W8F4701T5E', lcsc: 'C17673', x: 250, y: 650, bom: false, title: '【备用·默认不焊】SCL 上拉 4.7k', nets: { 1: 'I2C_SCL', 2: '+3V3' } },
    { des: 'R5', q: '0805W8F4701T5E', lcsc: 'C17673', x: 250, y: 580, bom: false, title: '【备用·默认不焊】SDA 上拉 4.7k', nets: { 1: 'I2C_SDA', 2: '+3V3' } },
    // ---- v2.2 补光灯（USB-A 母座 + 低边 MOS）----
    { des: 'J8', q: 'USB-A-F', lcsc: 'C2904892', x: 450, y: 600, title: '补光灯 USB-A（5V ≤1A）', nets: { 1: '+5V', 2: 'USB_DCP', 3: 'USB_DCP', 4: 'LAMP_N' } },
    { des: 'Q1', q: 'AO3400A_C20917', lcsc: 'C20917', x: 650, y: 720, title: '补光灯开关 MOS (AO3400A)', nets: { 1: 'LAMP_GATE', 2: 'GND', 3: 'LAMP_N' } },
    { des: 'R6', q: '0805W8F1000T5E', lcsc: 'C17408', x: 450, y: 760, title: 'IO27 PWM → 栅极 100Ω', nets: { 1: 'LAMP_PWM', 2: 'LAMP_GATE' } },
    { des: 'R7', q: '0805W8F1003T5E', lcsc: 'C149504', x: 450, y: 690, title: '栅极下拉 100k（上电灯灭）', nets: { 1: 'LAMP_GATE', 2: 'GND' } },
    { des: 'D1', q: 'SS34_C8678', lcsc: 'C8678', x: 650, y: 600, title: '续流二极管 SS34', nets: { 1: '+5V', 2: 'LAMP_N' } },
    { des: 'J9', q: 'PZ254V-11-04P', lcsc: 'C2691448', x: 650, y: 530, title: '光照 BH1750 GND/3V3/SCL/SDA', nets: { 1: 'GND', 2: '+3V3', 3: 'I2C_SCL', 4: 'I2C_SDA' } },
    // ---- v2.2 扩展口 2x12 ----
    { des: 'J10', q: 'PZ254V-12-24P', lcsc: 'C492429', x: 450, y: 160, title: '扩展口 2x12（全部空闲 GPIO）', nets: {
      1: '+5V', 2: '+5V', 3: 'GND', 4: 'GND', 5: '+3V3', 6: '+3V3', 7: 'I2C_SDA', 8: 'I2C_SCL',
      9: 'EXP_IO16', 10: 'EXP_IO17', 11: 'EXP_IO32', 12: 'EXP_IO36', 13: 'EXP_IO34', 14: 'EXP_IO35', 15: 'EXP_IO4', 16: 'EXP_IO5',
      17: 'EXP_IO18', 18: 'EXP_IO19', 19: 'EXP_IO23', 20: 'EXP_IO13', 21: 'EXP_IO14', 22: 'EXP_IO15', 23: 'EXP_IO2', 24: 'EXP_IO12' } },
    // ---- v2.3 充放电板开关键（经 J11 接 YD-UPS KEY/GND）----
    { des: 'SW1', q: 'TS-1187A-B-A-B', lcsc: 'C318884', x: 900, y: 760, title: 'UPS 开关键（对角脚 1/4）', nets: { 1: 'UPS_KEY', 4: 'GND' } },
    { des: 'J11', q: 'PZ254V-11-02P', lcsc: 'C492401', x: 1100, y: 780, title: 'UPS KEY/GND', nets: { 1: 'UPS_KEY', 2: 'GND' } },
    // ---- v2.4 水泵快拆 + 外壳按钮 ----
    { des: 'J13', q: 'USB-A-F', lcsc: 'C2904892', x: 900, y: 690, title: '水泵 USB-A（快拆）', nets: { 1: '+5V', 2: 'USB_DCP2', 3: 'USB_DCP2', 4: 'PUMP_N' } },
    { des: 'D2', q: 'SS34_C8678', lcsc: 'C8678', x: 1100, y: 700, title: '水泵续流 SS34', nets: { 1: '+5V', 2: 'PUMP_N' } },
    { des: 'J12', q: 'PZ254V-11-02P', lcsc: 'C492401', x: 1100, y: 820, title: '外壳电源按钮 EXT KEY', nets: { 1: 'UPS_KEY', 2: 'GND' } },
    // ---- v2.6 水泵 MOS 低边开关（继电器触点并联作备份）----
    { des: 'Q2', q: 'AO3400A_C20917', lcsc: 'C20917', x: 250, y: 150, title: '水泵开关 MOS (AO3400A)', nets: { 1: 'PUMP_GATE', 2: 'GND', 3: 'PUMP_N' } },
    { des: 'R8', q: '0805W8F1000T5E', lcsc: 'C17408', x: 100, y: 220, title: 'IO26 → 栅极 100Ω', nets: { 1: 'PUMP_CTRL', 2: 'PUMP_GATE' } },
    { des: 'R9', q: '0805W8F1003T5E', lcsc: 'C149504', x: 100, y: 80, title: '栅极下拉 100k', nets: { 1: 'PUMP_GATE', 2: 'GND' } },
  ];

  const cache = {};
  const STUB = 70;
  const segs = [];
  for (const p of parts) {
    if (!cache[p.lcsc]) {
      // 先用器件型号搜索并要求 LCSC 编号一致；按 LCSC 编号搜会混进“同编号的通用库器件”
      // （如 HDR-M_2.54_1x3P），属性和立创商城对不上，所以编号搜索只作兜底，并优先取型号同名的那条
      let hit;
      for (const key of [p.q, p.lcsc]) {
        const res = (await eda.lib_Device.search(key, undefined, undefined, undefined, 50)) || [];
        const same = res.filter((d) => d.supplierId === p.lcsc);
        hit = same.find((d) => d.name === p.q) || same.find((d) => !/^HDR-[MF]_/.test(d.footprintName)) || same[0];
        if (hit) break;
      }
      cache[p.lcsc] = hit;
    }
    const dev = cache[p.lcsc];
    if (!dev) { log.warn.push(`${p.des}: 找不到 ${p.lcsc}`); continue; }
    const c = await eda.sch_PrimitiveComponent.create(dev, p.x, p.y, undefined, 0, false, p.bom !== false, true);
    if (!c) { log.warn.push(`${p.des}: 放置失败`); continue; }
    await eda.sch_PrimitiveComponent.modify(c, { designator: p.des });
    const pins = (await c.getAllPins()) || [];
    const info = { des: p.des, lcsc: p.lcsc, name: dev.name, fp: dev.footprintName, pins: [] };
    for (const pin of pins) {
      const n = pin.getState_PinNumber();
      const px = pin.getState_X(), py = pin.getState_Y();
      // 引脚朝向：rotation 0→+x，90→+y，180→-x，270→-y（导线沿引脚方向向外伸出）
      const rot = ((pin.getState_Rotation() % 360) + 360) % 360;
      const dx = rot === 0 ? 1 : rot === 180 ? -1 : 0;
      const dy = rot === 90 ? 1 : rot === 270 ? -1 : 0;
      const net = p.nets[n];
      if (net) {
        // 共线重叠的导线会被编辑器合并成同一网络 → 不同网络时等于短路，必须报出来
        const seg = [px, py, px + dx * STUB, py + dy * STUB];
        for (const s of segs) {
          const sameH = seg[1] === seg[3] && s.seg[1] === s.seg[3] && seg[1] === s.seg[1];
          const sameV = seg[0] === seg[2] && s.seg[0] === s.seg[2] && seg[0] === s.seg[0];
          const a = sameH ? [seg[0], seg[2], s.seg[0], s.seg[2]] : sameV ? [seg[1], seg[3], s.seg[1], s.seg[3]] : null;
          if (a && Math.max(Math.min(a[0], a[1]), Math.min(a[2], a[3])) <= Math.min(Math.max(a[0], a[1]), Math.max(a[2], a[3])) && s.net !== net)
            log.warn.push(`短路风险：${p.des}.${n}(${net}) 与 ${s.who}(${s.net}) 导线重叠`);
        }
        segs.push({ seg, net, who: `${p.des}.${n}` });
        let w;
        try { w = await eda.sch_PrimitiveWire.create([px, py, px + dx * STUB, py + dy * STUB], net); } catch (e) { w = undefined; }
        if (!w) {
          try { w = await eda.sch_PrimitiveWire.create([px, py, px - dx * STUB, py - dy * STUB], net); } catch (e) { w = undefined; }
          log.warn.push(`${p.des}.${n} rot=${rot} 正向失败，反向${w ? '成功' : '也失败'}`);
        }
      } else {
        try { await eda.sch_PrimitivePin.modify(pin, { noConnected: true }); } catch (e) { log.warn.push(`${p.des}.${n} NC: ${e.message}`); }
      }
      if (p.labels) await eda.sch_PrimitiveText.create(p.x + 20, py, `${n} ${p.labels[+n - 1]}`, 0, null, null, 7);
      info.pins.push([n, pin.getState_PinName(), px, py, net || 'NC']);
    }
    if (p.title) await eda.sch_PrimitiveText.create(p.x - 60, p.y + 20 + pins.length * 5, p.title, 0, null, null, 8);
    log.parts.push(info);
  }
  await eda.sch_Document.save();
  await eda.dmt_EditorControl.zoomToAllPrimitives();
  return JSON.stringify(log);
})()
