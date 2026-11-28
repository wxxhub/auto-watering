// 在嘉立创EDA专业版网页编辑器中运行（PCB1 标签页，先跑 place_pcb.js）。
// 1) 给大电流网络设 1.0mm 线宽规则（自动布线会按规则走粗线）
// 2) 清掉旧走线/铺铜，启动自动布线后台作业（同步调用会让 Orca 超时）
// 之后运行 finish_pcb.js：等布线完成 → GND 铺铜 → DRC → 检查大电流网络线宽
(async () => {
  const eda = window._EXTAPI_ROOT_;
  // 先切到 PCB1 标签（如果当前是 3D 预览或原理图，绘图接口会失败）
  { const t = await eda.dmt_EditorControl.openDocument('db7fa55b1fc12897'); await eda.dmt_EditorControl.waitForDocumentReady(t, 20000); }
  const log = { warn: [] };
  // 某类图元一个都没有时，getAll/getAllPrimitiveId 会抛错而不是返回空数组
  const ids = async (api) => { try { return (await api.getAllPrimitiveId()) || []; } catch (e) { return []; } };
  const all = async (api) => { try { return (await api.getAll()) || []; } catch (e) { return []; } };
  const POWER_NETS = ['+5V', 'GND', 'PUMP_N', 'LAMP_N'];

  // ---- 线宽规则：在当前规则配置里加一条 POWER_1MM，再让大电流网络引用它 ----
  const cur = await eda.pcb_Drc.getCurrentRuleConfiguration();
  const track = cur.config.Physics.Track;
  const base = track.copperThickness1oz;
  track.POWER_1MM = { ...JSON.parse(JSON.stringify(base)), editName: 'POWER_1MM', isSetDefault: false };
  for (const k of Object.keys(track.POWER_1MM.form.data)) track.POWER_1MM.form.data[k] = { minValue: 0.8, defaultValue: 1.0, maxValue: 2.54 };
  log.cfg = await eda.pcb_Drc.overwriteCurrentRuleConfiguration(cur.config);
  const rules = await eda.pcb_Drc.getNetRules();
  for (const r of rules) if (POWER_NETS.includes(r.name)) r.Track = 'POWER_1MM';
  log.rules = await eda.pcb_Drc.overwriteNetRules(rules);
  log.ruleCheck = (await eda.pcb_Drc.getNetRules()).filter((r) => POWER_NETS.includes(r.name)).map((r) => `${r.name}:${r.Track}`);

  // ---- 清掉旧走线 / 带网络的过孔（安装孔无网络，保留）/ 铺铜 ----
  const lines = await ids(eda.pcb_PrimitiveLine);
  if (lines.length) await eda.pcb_PrimitiveLine.delete(lines);
  const vias = (await all(eda.pcb_PrimitiveVia)).filter((v) => v.getState_Net());
  if (vias.length) await eda.pcb_PrimitiveVia.delete(vias.map((v) => v.getState_PrimitiveId()));
  const pours = await ids(eda.pcb_PrimitivePour);
  if (pours.length) await eda.pcb_PrimitivePour.delete(pours);

  // 必须用 keep：remove 会删掉所有已有过孔——包括用无网络过孔做的 8 个安装孔（旧走线上面已经自己清过了）
  const job = await eda.pcb_Document.startAutoRouting({ existingPrimitiveMode: 'keep', cornerStyle: 0, optimization: 1, layers: [1, 2] });
  log.jobId = job && job.jobId;
  return JSON.stringify(log);
})()
