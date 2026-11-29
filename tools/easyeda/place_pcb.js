// 在嘉立创EDA专业版网页编辑器中运行（当前标签页需为 PCB1，且已从原理图导入元件）。
// 画板框、放安装孔、按固定坐标摆放元件、加丝印说明。重复运行会先清掉本脚本画的东西。
// 单位：mm（内部换算为 mil）。坐标原点在板子左下角，Y 轴向上（俯视图）。
(async () => {
  const eda = window._EXTAPI_ROOT_;
  // 先切到 PCB1 标签（如果当前是 3D 预览或原理图，绘图接口会失败）
  { const t = await eda.dmt_EditorControl.openDocument('db7fa55b1fc12897'); await eda.dmt_EditorControl.waitForDocumentReady(t, 20000); }
  const MM = 39.3701;
  const m = (v) => v * MM;
  const log = { placed: [], warn: [] };
  // 某类图元一个都没有时，getAll/getAllPrimitiveId 会抛错而不是返回空数组
  const ids = async (api) => { try { return (await api.getAllPrimitiveId()) || []; } catch (e) { return []; } };
  const all = async (api) => { try { return (await api.getAll()) || []; } catch (e) { return []; } };

  const W = 98, H = 74;            // 板子尺寸（v2.2：加宽给扩展口，加高给补光灯电路）
  const ROW = 25.4;                // ESP32 两排针间距（用户实测）
  const PIN1_Y = 67.5;             // ESP32 第 1 脚（天线端）Y
  const U1_CY = PIN1_Y - 14 * 2.54 / 2;

  // vertical=true：竖放且 1 脚朝上；否则横放且 1 脚朝左
  const place = {
    U1A: { x: 11, y: U1_CY, vertical: true },
    U1B: { x: 11 + ROW, y: U1_CY, vertical: true },
    J3: { x: 63, y: 67 },
    R4: { x: 55, y: 60.5 }, R5: { x: 55, y: 56.5 }, R3: { x: 55, y: 50.5 },
    R1: { x: 55, y: 42.5 }, R2: { x: 55, y: 37.5 }, C1: { x: 55, y: 32.5 },
    J10: { x: 72, y: 46, vertical: true },     // 2x12 扩展口
    J1: { x: 91, y: 58.5, vertical: true }, J2: { x: 91, y: 50.5, vertical: true },
    J4: { x: 91, y: 42.5, vertical: true }, J6: { x: 91, y: 34.5, vertical: true },
    J9: { x: 91, y: 26, vertical: true },      // 光照传感器 I2C
    // 底部板边（左→右）：5V 输入 | 水泵快拆 | 补光灯 USB | 继电器触点。避开 ESP32 USB 插线区 x≈18–30
    J5: { x: 37, y: 7.5 }, J13: { x: 50, y: 8.0, rot: 0 }, J8: { x: 68, y: 8.0, rot: 0 }, J7: { x: 84, y: 7.5 },
    C2: { x: 40, y: 18 }, C3: { x: 40, y: 21.5 }, C4: { x: 40, y: 25 },
    D2: { x: 56, y: 15 }, D1: { x: 56, y: 19 }, R6: { x: 56, y: 23.5 }, R7: { x: 56, y: 27.5 },
    Q1: { x: 78, y: 15, rot: 0 },
    // 水泵 MOS（Q2）及栅极电阻，电阻竖放
    Q2: { x: 63, y: 16.5, rot: 0 }, R8: { x: 48, y: 23, vertical: true }, R9: { x: 45, y: 23, vertical: true },
    // 左下：充放电板开关键 + 引线插座（靠近背面的充放电板）
    SW1: { x: 7.5, y: 22 }, J11: { x: 7.5, y: 12, vertical: true }, J12: { x: 7.5, y: 30 },
  };

  // ---- 清理：板框、走线、过孔、铺铜、文字 ----
  const clear = async (api, ids) => { if (ids && ids.length) await api.delete(ids); };
  await clear(eda.pcb_PrimitivePolyline, await ids(eda.pcb_PrimitivePolyline));
  await clear(eda.pcb_PrimitiveLine, await ids(eda.pcb_PrimitiveLine));
  await clear(eda.pcb_PrimitiveVia, await ids(eda.pcb_PrimitiveVia));
  await clear(eda.pcb_PrimitivePour, await ids(eda.pcb_PrimitivePour));
  await clear(eda.pcb_PrimitiveString, await ids(eda.pcb_PrimitiveString));

  // ---- 板框 ----
  // 注意：文档说多边形用 SVG 坐标（Y 向下），但实测 'R' 矩形的 (x, y) 是笛卡尔坐标下的左上角，向下延伸 height
  const outline = eda.pcb_MathPolygon.createPolygon(['R', 0, m(H), m(W), m(H), 0, m(2)]);
  const ol = await eda.pcb_PrimitivePolyline.create('', 11 /* BOARD_OUTLINE */, outline, 10);
  if (!ol) log.warn.push('板框创建失败');

  // ---- 摆放元件 ----
  const comps = await eda.pcb_PrimitiveComponent.getAll();
  for (const c of comps) {
    const des = c.getState_Designator();
    const p = place[des];
    if (!p) { log.warn.push(`${des} 没有指定位置`); continue; }
    const id = c.getState_PrimitiveId();
    let rot = p.rot ?? (p.vertical ? 270 : 0);
    await eda.pcb_PrimitiveComponent.modify(id, { x: m(p.x), y: m(p.y), rotation: rot, layer: 1 });
    // 校验 1 脚方向，不对就转 180°
    const pads = await eda.pcb_PrimitiveComponent.getAllPinsByPrimitiveId(id);
    const p1 = pads.find((q) => q.getState_PadNumber() === '1');
    const pn = pads.reduce((a, q) => (+q.getState_PadNumber() > +a.getState_PadNumber() ? q : a));
    const ok = p.vertical ? p1.getState_Y() > pn.getState_Y() : p1.getState_X() < pn.getState_X();
    if (!ok && p.rot === undefined) { rot = (rot + 180) % 360; await eda.pcb_PrimitiveComponent.modify(id, { rotation: rot }); }
    const pads2 = await eda.pcb_PrimitiveComponent.getAllPinsByPrimitiveId(id);
    const q1 = pads2.find((q) => q.getState_PadNumber() === '1');
    log.placed.push([des, p.x, p.y, rot, 'pad1(mm)', +(q1.getState_X() / MM).toFixed(2), +(q1.getState_Y() / MM).toFixed(2)]);
  }

  // ---- 安装孔：M3（孔 3.2mm，焊环 6mm）----
  for (const [x, y] of [[3.5, 3.5], [W - 3.5, 3.5], [3.5, H - 3.5], [W - 3.5, H - 3.5]]) {
    const v = await eda.pcb_PrimitiveVia.create('', m(x), m(y), m(3.2), m(6));
    if (!v) log.warn.push(`安装孔 ${x},${y} 失败`);
  }

  // ---- 充放电板 YD-UPS-IP5306（60x37mm）：装在本板底面，M3 铜柱 ≥10mm ----
  // 厂家尺寸图：4 孔成 32x30mm 矩形，孔距 Type-C 侧板边 13.5mm、距 USB-A 侧板边 14.5mm、距长边 3.5mm。
  // 这里竖放：Type-C 朝本板下边（y≈1），元件面朝下（按键/电量灯朝外可见）。矩形孔位翻面不变。
  const UPS = { x0: 12.5, y0: 1, w: 37, h: 60 };           // 外形（本板坐标，mm）
  const upsHoles = [[16, 14.5], [46, 14.5], [16, 46.5], [46, 46.5]];
  for (const [x, y] of upsHoles) {
    const v = await eda.pcb_PrimitiveVia.create('', m(x), m(y), m(3.2), m(6));
    if (!v) log.warn.push(`UPS 安装孔 ${x},${y} 失败`);
  }
  // 螺丝头（M3 约 Φ5.5）不能压到顶层焊盘：检查孔心到所有焊盘的距离
  const allPads = [];
  for (const c of await eda.pcb_PrimitiveComponent.getAll()) {
    for (const q of (await eda.pcb_PrimitiveComponent.getAllPinsByPrimitiveId(c.getState_PrimitiveId())) || [])
      allPads.push([c.getState_Designator() + '.' + q.getState_PadNumber(), q.getState_X() / MM, q.getState_Y() / MM]);
  }
  log.upsClearance = upsHoles.map(([x, y]) => {
    const near = allPads.map(([n, px, py]) => [n, Math.hypot(px - x, py - y)]).sort((a, b) => a[1] - b[1])[0];
    if (near[1] < 4.4) log.warn.push(`UPS 孔 ${x},${y} 离焊盘 ${near[0]} 只有 ${near[1].toFixed(2)}mm（需 ≥4.4）`);
    return [x, y, near[0], +near[1].toFixed(2)];
  });
  // 底层丝印画外形 + 说明（底层丝印 = 4，文字镜像）
  const upsOutline = eda.pcb_MathPolygon.createPolygon(['R', m(UPS.x0), m(UPS.y0 + UPS.h), m(UPS.w), m(UPS.h), 0, 0]);
  if (!(await eda.pcb_PrimitivePolyline.create('', 4, upsOutline, m(0.2)))) log.warn.push('UPS 外形丝印失败');

  // ---- 【备份】继电器模块安装孔：孔距 20x30mm，模块装在本板背面右半边 ----
  // 位置手工选在 J10 扩展口两侧的空隙里；正面螺丝头（M3 约 Φ5.5）既不能压焊盘（≥4.4mm），也不能压元件本体
  const relayHoles = [[65.2, 32], [85.2, 32], [65.2, 62], [85.2, 62]];
  for (const [x, y] of relayHoles) {
    if (!(await eda.pcb_PrimitiveVia.create('', m(x), m(y), m(3.2), m(6)))) log.warn.push(`继电器安装孔 ${x},${y} 失败`);
  }
  const bodies = [];
  for (const c of await eda.pcb_PrimitiveComponent.getAll()) {
    const des = c.getState_Designator();
    const ps = (await eda.pcb_PrimitiveComponent.getAllPinsByPrimitiveId(c.getState_PrimitiveId())) || [];
    const xs = ps.map((q) => q.getState_X() / MM), ys = ps.map((q) => q.getState_Y() / MM);
    const e = /^Q/.test(des) ? 1.5 : /^J(8|13)$/.test(des) ? 7 : /^[RC]/.test(des) ? 1.0 : 1.8;   // 本体近似 = 焊盘包围盒外扩
    bodies.push([Math.min(...xs) - e, Math.min(...ys) - e, Math.max(...xs) + e, Math.max(...ys) + e, des]);
  }
  log.relayClearance = relayHoles.map(([x, y]) => {
    const pad = allPads.map(([n, px, py]) => [n, Math.hypot(px - x, py - y)]).sort((a, b) => a[1] - b[1])[0];
    const body = bodies.map(([x0, y0, x1, y1, d]) => [d, Math.hypot(Math.max(x0, Math.min(x, x1)) - x, Math.max(y0, Math.min(y, y1)) - y)]).sort((a, b) => a[1] - b[1])[0];
    if (pad[1] < 4.4) log.warn.push(`继电器孔 ${x},${y} 离焊盘 ${pad[0]} 只有 ${pad[1].toFixed(2)}mm`);
    if (body[1] < 3.1) log.warn.push(`继电器孔 ${x},${y} 螺丝头压到 ${body[0]} 本体`);
    return [x, y, pad[0], +pad[1].toFixed(2), body[0], +body[1].toFixed(2)];
  });
  const relayOutline = eda.pcb_MathPolygon.createPolygon(['R', m(62.2), m(65), m(26), m(36), 0, 0]);
  if (!(await eda.pcb_PrimitivePolyline.create('', 4, relayOutline, m(0.2)))) log.warn.push('继电器外形丝印失败');

  // ---- 丝印（顶层丝印 = 3）----
  const txt = async (x, y, s, size = 1.0, align = 5, rot = 0) => {
    const t = await eda.pcb_PrimitiveString.create(3, m(x), m(y), s, 'default', m(size), m(0.15), align, rot, false, 0, false, false);
    if (!t) log.warn.push(`丝印失败: ${s}`);
  };
  const pinLabels = (des, labels) => {
    const p = place[des]; const n = labels.length;
    return labels.map((s, i) => txt(p.x - 2.0, p.y + ((n - 1) / 2 - i) * 2.54, s, 0.9, 8));
  };
  await Promise.all([
    ...pinLabels('J1', ['3V3', 'GND', 'SOIL']),
    ...pinLabels('J2', ['WATER', 'GND']),
    ...pinLabels('J4', ['5V', 'GND', 'IN']),
    ...pinLabels('J6', ['BAT+', 'GND']),
    ...pinLabels('J9', ['GND', '3V3', 'SCL', 'SDA']),
    txt(5.7, 13.27, 'KEY', 0.8, 8), txt(5.7, 10.73, 'GND', 0.8, 8),
  ]);
  await txt(91, 62.5, 'SOIL', 1.0); await txt(91, 53.8, 'LEVEL', 1.0);
  await txt(91, 46.5, 'RELAY', 1.0); await txt(91, 37.3, 'BAT', 1.0); await txt(91, 31.0, 'LIGHT', 1.0);
  ['GND', 'VCC', 'SCL', 'SDA'].forEach((s, i) => txt(63 + (i - 1.5) * 2.54, 69.6, s, 0.7));
  await txt(63, 63.6, 'OLED', 1.0);
  // J10 双排：奇数脚在左列、偶数脚在右列，1/2 脚在最上
  const L10 = ['5V', 'GND', '3V3', 'SDA', 'IO16', 'IO32', 'IO34', 'IO4', 'IO18', 'IO23', 'IO14', 'IO2*'];
  const R10 = ['5V', 'GND', '3V3', 'SCL', 'IO17', 'IO36', 'IO35', 'IO5', 'IO19', 'IO13', 'IO15*', 'IO12*'];
  for (let i = 0; i < 12; i++) {
    const y = 46 + (5.5 - i) * 2.54;
    await txt(72 - 2.54 / 2 - 1.6, y, L10[i], 0.75, 8);
    await txt(72 + 2.54 / 2 + 1.6, y, R10[i], 0.75, 2);
  }
  await txt(72, 62.0, 'EXPANSION', 1.0); await txt(72, 30.0, '* boot pins', 0.7);
  await txt(37, 13.2, '5V IN  + -', 1.0); await txt(50, 12.0, 'PUMP (USB)', 1.0);
  await txt(84, 13.2, 'RELAY COM NO', 0.9); await txt(68, 12.0, 'LIGHT (USB)', 1.0);
  await txt(7.5, 32.4, 'EXT KEY', 0.8);
  await txt(46.8, 55.5, 'R3 R4 R5 OPTIONAL', 0.8, 5, 90);
  await txt(23.7, 70.5, 'ANTENNA ^', 1.0); await txt(23.7, 28.5, 'ESP32 DOIT V1  USB v', 1.0);
  await txt(26, 3.0, 'AUTO WATERING v2.7-SMT', 1.2);
  await txt(7.5, 26.2, 'UPS PWR', 0.9); await txt(7.5, 16.0, 'UPS KEY', 0.8);
  // 底面说明（镜像文字）
  for (const [x, y, t] of [[31, 34, 'YD-UPS-IP5306 HERE'], [31, 31.5, 'M3 STANDOFF 12mm'], [31, 4.5, 'TYPE-C THIS EDGE'], [75.2, 48.5, 'RELAY MODULE'], [75.2, 46, '(BACKUP)']]) {
    const st = await eda.pcb_PrimitiveString.create(4, m(x), m(y), t, 'default', m(1.2), m(0.15), 5, 0, false, 0, true, false);
    if (!st) log.warn.push('底层丝印失败: ' + t);
  }

  await eda.pcb_Document.save();
  await eda.pcb_Document.zoomToBoardOutline();
  return JSON.stringify(log);
})()
