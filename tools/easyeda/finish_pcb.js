// 在 route_pcb.js 启动的自动布线作业完成后运行：GND 铺铜（避开 ESP32 天线区）→ 保存 → DRC + 飞线检查。
(async () => {
  const eda = window._EXTAPI_ROOT_;
  // 先切到 PCB1 标签（如果当前是 3D 预览或原理图，绘图接口会失败）
  { const t = await eda.dmt_EditorControl.openDocument('db7fa55b1fc12897'); await eda.dmt_EditorControl.waitForDocumentReady(t, 20000); }
  const MM = 39.3701, m = (v) => v * MM;
  const TOP = 1, BOTTOM = 2, W = 98, H = 74;
  const log = { warn: [] };
  // 某类图元一个都没有时，getAll/getAllPrimitiveId 会抛错而不是返回空数组
  const ids = async (api) => { try { return (await api.getAllPrimitiveId()) || []; } catch (e) { return []; } };
  const all = async (api) => { try { return (await api.getAll()) || []; } catch (e) { return []; } };
  const old = await ids(eda.pcb_PrimitivePour);
  if (old.length) await eda.pcb_PrimitivePour.delete(old);
  // 'L' 多边形必须首尾闭合；扣掉左上角天线区（x<43, y>69）
  const poly = eda.pcb_MathPolygon.createPolygon([0, 0, 'L', m(W), 0, m(W), m(H), m(43), m(H), m(43), m(69), 0, m(69), 0, 0]);
  for (const layer of [TOP, BOTTOM]) {
    if (!(await eda.pcb_PrimitivePour.create('GND', layer, poly, 'solid', false, `GND_${layer === TOP ? 'TOP' : 'BOT'}`, 1)))
      log.warn.push(`铺铜失败 layer ${layer}`);
  }
  await eda.pcb_PrimitivePour.rebuildAllCopperRegions();
  await eda.pcb_Document.save();
  const drc = await eda.pcb_Drc.checkDetailed();
  log.drc = { state: drc.state, total: drc.totalCount, violations: (drc.violations || []).slice(0, 20).map((v) => JSON.stringify(v).slice(0, 250)) };
  log.ratlines = (await eda.pcb_Document.getRatlines()).total;
  const w = {};
  for (const l of await all(eda.pcb_PrimitiveLine)) {
    const k = `${l.getState_Net()}@${l.getState_Layer() === TOP ? 'T' : 'B'}/${(l.getState_LineWidth() / MM).toFixed(2)}`;
    w[k] = (w[k] || 0) + 1;
  }
  log.tracks = w;
  // 安装孔（无网络过孔）必须还在：四角 4 + 充放电板 4 + 继电器备份 4
  log.mountHoles = (await all(eda.pcb_PrimitiveVia)).filter((v) => !v.getState_Net()).length;
  if (log.mountHoles !== 12) log.warn.push(`安装孔数量 ${log.mountHoles}，应为 12`);
  // 大电流网络里不能有细于 0.8mm 的线
  log.thinPower = Object.entries(w).filter(([k]) => /^(\+5V|GND|PUMP_N|LAMP_N)@/.test(k) && parseFloat(k.split('/')[1]) < 0.8);
  return JSON.stringify(log);
})()
