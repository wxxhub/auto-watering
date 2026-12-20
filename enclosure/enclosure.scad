// 自动浇花系统 户外防水外壳 v2（参数化，OpenSCAD）
// 适配硬件：底板 v2.7 (98×74mm) + Seengreat Solar Energy Manager C (60×35mm) + 18650/软包电池 + 0.96" OLED
// 渲染命令：
//   openscad -D 'part="base"'     -o base.stl enclosure.scad
//   openscad -D 'part="lid"'      -o lid.stl  enclosure.scad
//   openscad -D 'part="assembly"' -o preview.png enclosure.scad
//
// 坐标系（单位 mm）：
//   盒子内腔左前下角为原点；
//   +X 向右，+Y 向上（安装挂耳侧 / ESP32 Wi-Fi 天线侧），-Y 向下（底部 4 路 PG7 格兰头出线侧），+Z 朝盒盖方向。
//
// v2 防水与结构升级：
//   1. 全单层平铺布局：开盖即可操作新电源板开关、Type-C 应急口、看 4 格电灯，无需拆主板；总厚比 v1 薄 15mm。
//   2. 顶/左/右三面 0 开孔，仅底墙（Y=0）开 4 个 PG7 防水格兰头孔，配合挂耳自然“出线朝下”防雨水倒灌。
//   3. 取消 v1 穿透底板的扎带通孔，改用内腔凸起扎带桥，外壳底面 100% 实心无漏点。
//   4. 盒盖新增 Φ2mm 硅胶密封圈槽 + 外缘 3mm 防雨帽檐（倒扣覆盖接缝），6 颗 M3 螺丝全在密封圈外侧。

part = "assembly";
$fn = 48;

// ---------------- 基本壳体参数 ----------------
wall      = 3.0;    // 侧壁厚
floor_t   = 3.0;    // 底厚（实心无通孔）
lid_t     = 3.5;    // 盖顶厚
corner_r  = 6.0;    // 盒体外圆角
skirt_t   = 2.0;    // 盒盖外沿防雨帽檐壁厚
skirt_h   = 3.0;    // 盒盖外沿防雨帽檐下垂高度（遮挡盖缝防淋雨）
skirt_gap = 0.35;   // 帽檐与底座外壁单边配合间隙（适配 FDM 3D 打印）
boss_r    = 5.5;    // 外侧螺丝柱半径（位于密封圈与防雨檐外侧）

// ---------------- 内部模块尺寸 ----------------
// 1. 电池位（左侧，兼容 18650 单节电池盒 21×78×20 或软包锂电）[可按实际电池微调]
batt = [22, 80, 21];

// 2. Seengreat Solar Energy Manager C（实测 60×35mm，四角孔距 55×30mm，M2.5 螺丝）
//    壳内竖放（旋转 90°）：宽 35mm × 高 60mm；四孔对称，可按需正向或倒向安装
sg_w = 35; sg_d = 60; sg_t = 1.6;
sg_holes = [[2.5, 2.5], [32.5, 2.5], [2.5, 57.5], [32.5, 57.5]];
sg_standoff_h = 5.0;
sg_pilot_d    = 2.2; // M2.5 自攻/直接拧入（配合板子自带 M2.5 螺丝）

// 3. 底板 v2.7（98×74mm，四角 M3 安装孔）
pcb_w = 98; pcb_d = 74; pcb_t = 1.6;
pcb_holes = [[3.5, 3.5], [94.5, 3.5], [3.5, 70.5], [94.5, 70.5]];
pcb_standoff_h = 6.0; // 底部留 6mm 给直插焊脚空间
above_pcb      = 28.4;// 主板上方空间：ESP32(16mm) + 杜邦线弯折 + 盖子背面 OLED(8mm)

// ---------------- 内腔单层布局 ----------------
gap_side    = 3.5;
bottom_room = 28.0; // 底墙到主板下沿：留给 PG7 螺母(10mm) + J13 水泵插头弯折(24mm)
top_room    = 14.0; // 主板上沿到顶墙：ESP32 天线伸出约 6mm，再留 8mm 净空

batt_x0 = 5.5;                     // 左侧留 5.5mm 给电池左侧扎带穿环空间
batt_y0 = 22.0;

sg_x0   = batt_x0 + batt[0] + 6.5; // 34.0（给电池右侧扎带桥留足间隙）
sg_y0   = 26.0;                    // 底边离底墙 26mm，完全避开 PG7 螺母

pcb_x0  = sg_x0 + sg_w + 6.5;      // 75.5（与电源板留 6.5mm 走线通道）
pcb_y0  = bottom_room;             // 28.0

IW = pcb_x0 + pcb_w + gap_side;    // 173.5 mm
ID = pcb_y0 + pcb_d + top_room;    // 116.0 mm
IH = pcb_standoff_h + pcb_t + above_pcb; // 36.0 mm
OW = IW + 2*wall;                  // 179.5 mm
OD = ID + 2*wall;                  // 122.0 mm
OH = IH + floor_t;                 // 39.0 mm

// ---------------- 密封圈 & 紧固件 ----------------
// 盖子底面沿底座侧壁中线开槽，压 Φ2.0mm 硅胶圆条（压缩率 ~20%）
groove_w = 2.4;
groove_d = 1.6;

// M3 热熔铜螺母（外径 4.2mm、深 5.7mm）[买到后核对]
insert_d    = 4.2;
insert_h    = 6.0;
screw_clear = 3.4;

// 6 颗外侧螺丝柱（避开底墙 4 个 PG7 孔和顶墙挂耳）
boss_out   = wall + skirt_gap + skirt_t + boss_r - 1.2; // 外移避让防雨帽檐
mid_boss_x = 89.0; // 位于电源板和主板之间的空档
boss_pos = [
  [-boss_out + 2.5, -boss_out + 2.5],
  [IW + boss_out - 2.5, -boss_out + 2.5],
  [-boss_out + 2.5, ID + boss_out - 2.5],
  [IW + boss_out - 2.5, ID + boss_out - 2.5],
  [mid_boss_x, -boss_out + 1.0],
  [mid_boss_x, ID + boss_out - 1.0]
];

// ---------------- 底墙开孔（全盒唯一开孔面：4× PG7 防水格兰头）----------------
pg7_d = 12.6;  // PG7 螺纹外径 12.5mm，开孔 12.6mm [买到后核对]
pg7_z = 17.0;  // 孔中心距内腔底面 17mm（下方距底面 7.5mm，上方距盒口 9.5mm）

// 从左到右：太阳能线 | 水泵线 | 土壤探头线 | 水位开关线
bottom_holes = [
  ["solar", 50.0],  // 正对 Seengreat 电源板
  ["pump",  114.0], // 对准主板 J13 水泵口附近
  ["soil",  138.0], // 对准主板右侧 J1 土壤口
  ["level", 162.0]  // 对准主板右侧 J2 水位口
];

// ---------------- 盒盖 OLED 视窗（已移除未用的 BH1750 窗口）----------------
oled_view   = [26.0, 15.0];       // 可视窗口
oled_recess = [31.0, 20.0, 1.2];  // 外侧 1mm 透明亚克力片粘接凹槽
oled_pos    = [pcb_x0 + 63.0, pcb_y0 + 45.0]; // 避开 ESP32，正对主板 J3 附近空旷区
oled_holes  = [23.5, 23.8];       // 0.96" OLED 四角 M2 孔距 [买到后核对]

// ---------------- 基础几何工具 ----------------
module rrect(w, d, h, r) {
  hull() for (x = [r, w - r], y = [r, d - r])
    translate([x, y, 0]) cylinder(r = r, h = h);
}

// 底座外轮廓 + 6 颗外侧螺丝柱（带加厚连接筋，打印牢固无悬空）
module base_outer(h) {
  translate([-wall, -wall, 0]) rrect(OW, OD, h, corner_r);
  for (p = boss_pos) {
    hull() {
      translate([p[0], p[1], 0]) cylinder(r = boss_r, h = h);
      // 桥接到最近盒壁
      cx = min(max(p[0], 0), IW);
      cy = min(max(p[1], 0), ID);
      translate([cx, cy, 0]) cylinder(r = boss_r * 0.75, h = h);
    }
  }
}

// 内部扎带桥（不穿透底板，100% 保持底面密封）
module ziptie_bridge(w = 6.0, span = 5.0, h = 4.2, thick = 1.8) {
  difference() {
    translate([-w/2, -span/2 - 2.0, 0]) cube([w, span + 4.0, h]);
    translate([-w/2 - 1, -span/2, 0]) cube([w + 2, span, h - thick]);
  }
}

// ---------------- 底座 ----------------
module base() {
  difference() {
    union() {
      translate([0, 0, -floor_t]) base_outer(OH);
    }
    // 掏空内腔
    translate([0, 0, 0]) rrect(IW, ID, IH + 1, max(corner_r - wall, 1.5));
    // 6 颗 M3 热熔铜螺母盲孔
    for (p = boss_pos)
      translate([p[0], p[1], IH - insert_h]) cylinder(d = insert_d, h = insert_h + 1);
    // 底墙（Y=0）4 个 PG7 防水格兰头通孔
    for (h = bottom_holes)
      translate([h[1], 0.5, pg7_z]) rotate([90, 0, 0]) cylinder(d = pg7_d, h = wall + 2);
  }

  // 1. 底板 v2.7 四根 M3 支柱（高 6mm，热熔 M3 铜螺母或 M3 自攻）
  for (h = pcb_holes)
    translate([pcb_x0 + h[0], pcb_y0 + h[1], 0]) difference() {
      cylinder(d = 7.6, h = pcb_standoff_h);
      translate([0, 0, max(pcb_standoff_h - insert_h, 0.8)])
        cylinder(d = insert_d, h = insert_h + 1);
    }

  // 2. Seengreat 电源板四根 M2.5 支柱（高 5mm，直接拧板子自带 M2.5 螺丝）
  for (h = sg_holes)
    translate([sg_x0 + h[0], sg_y0 + h[1], 0]) difference() {
      cylinder(d = 5.4, h = sg_standoff_h);
      translate([0, 0, 0.8]) cylinder(d = sg_pilot_d, h = sg_standoff_h);
    }

  // 3. 电池位挡边 + 底部内嵌扎带桥（零穿底孔）
  translate([batt_x0 - 1.5, batt_y0, 0]) cube([1.5, batt[1], 6.0]);
  translate([batt_x0 + batt[0], batt_y0, 0]) cube([1.5, batt[1], 6.0]);
  translate([batt_x0, batt_y0 - 1.5, 0]) cube([batt[0], 1.5, 5.0]);
  translate([batt_x0, batt_y0 + batt[1], 0]) cube([batt[0], 1.5, 5.0]);
  // 电池位左右两侧各两只内部扎带穿环（沿 Y 方向贴肋条，扎带沿 X 方向穿环捆住电池，0 穿底孔）
  for (y = [batt_y0 + 18, batt_y0 + 62]) {
    translate([batt_x0 - 2.2, y, 0]) ziptie_bridge(w = 3.2, span = 5.0, h = 4.6, thick = 1.8);
    translate([batt_x0 + batt[0] + 2.2, y, 0]) ziptie_bridge(w = 3.2, span = 5.0, h = 4.6, thick = 1.8);
  }

  // 4. 顶墙（Y=ID）两只挂耳：挂墙或用扎带绑阳台栏杆，确保底部格兰头朝下排水
  for (x = [34, IW - 34])
    translate([x, ID + wall, -floor_t]) difference() {
      hull() {
        translate([-9, -1, 0]) cube([18, 2, 4.5]);
        translate([0, 11, 0]) cylinder(r = 9, h = 4.5);
      }
      translate([0, 10, -1]) hull() {
        cylinder(d = 4.8, h = 6.5);
        translate([0, 3.5, 0]) cylinder(d = 4.8, h = 6.5);
      }
    }
}

// ---------------- 盒盖（打印时倒扣翻面：密封槽与防雨帽檐朝上，0 支撑）----------------
module lid() {
  skirt_pad = wall + skirt_gap + skirt_t;
  skirt_inner_pad = wall + skirt_gap;
  difference() {
    union() {
      // 盖板主体（与底座外框+螺丝柱齐平，并扩展到防雨帽檐外沿）
      translate([-skirt_pad, -skirt_pad, 0])
        rrect(IW + 2*skirt_pad, ID + 2*skirt_pad, lid_t, corner_r + skirt_gap + skirt_t);
      // 6 颗螺丝柱盖耳
      for (p = boss_pos) {
        hull() {
          translate([p[0], p[1], 0]) cylinder(r = boss_r, h = lid_t);
          cx = min(max(p[0], 0), IW);
          cy = min(max(p[1], 0), ID);
          translate([cx, cy, 0]) cylinder(r = boss_r * 0.75, h = lid_t);
        }
      }
      // 外缘下垂 3mm 防雨帽檐（倒扣罩住盖缝，避让螺丝柱桥接区）
      translate([0, 0, -skirt_h]) difference() {
        translate([-skirt_pad, -skirt_pad, 0])
          rrect(IW + 2*skirt_pad, ID + 2*skirt_pad, skirt_h + 0.1, corner_r + skirt_gap + skirt_t);
        translate([-skirt_inner_pad, -skirt_inner_pad, -0.5])
          rrect(IW + 2*skirt_inner_pad, ID + 2*skirt_inner_pad, skirt_h + 1.5, corner_r + skirt_gap);
        // 切开螺丝柱桥接处，防止帽檐撞底座螺丝柱
        for (p = boss_pos) {
          hull() {
            translate([p[0], p[1], -1]) cylinder(r = boss_r + 0.6, h = skirt_h + 2);
            cx = min(max(p[0], 0), IW);
            cy = min(max(p[1], 0), ID);
            translate([cx, cy, -1]) cylinder(r = boss_r * 0.8 + 0.6, h = skirt_h + 2);
          }
        }
      }
    }

    // 1. Φ2mm 硅胶 O 型圈密封槽（沿底座侧壁中线走一圈）
    translate([0, 0, -0.01]) difference() {
      translate([-wall/2 - groove_w/2, -wall/2 - groove_w/2, 0])
        rrect(IW + wall + groove_w, ID + wall + groove_w, groove_d, corner_r - wall/2 + groove_w/2);
      translate([-wall/2 + groove_w/2, -wall/2 + groove_w/2, -1])
        rrect(IW + wall - groove_w, ID + wall - groove_w, groove_d + 2, max(corner_r - wall/2 - groove_w/2, 0.5));
    }

    // 2. 6 颗 M3 沉头螺丝过孔
    for (p = boss_pos) translate([p[0], p[1], -1]) {
      cylinder(d = screw_clear, h = lid_t + 2);
      translate([0, 0, lid_t + 1 - 1.8]) cylinder(d1 = screw_clear, d2 = 6.6, h = 1.85);
    }

    // 3. OLED 可视窗口 + 外侧 1mm 透明亚克力片凹槽（四周打硅胶防水）
    translate([oled_pos[0] - oled_view[0]/2, oled_pos[1] - oled_view[1]/2, -1])
      cube([oled_view[0], oled_view[1], lid_t + 2]);
    translate([oled_pos[0] - oled_recess[0]/2, oled_pos[1] - oled_recess[1]/2, lid_t - oled_recess[2]])
      cube([oled_recess[0], oled_recess[1], oled_recess[2] + 1]);
  }

  // 4. OLED 背面 M2 安装柱（4 颗 M2×5 自攻螺丝）
  for (sx = [-1, 1], sy = [-1, 1])
    translate([oled_pos[0] + sx*oled_holes[0]/2, oled_pos[1] + sy*oled_holes[1]/2, -5.0])
      difference() {
        cylinder(d = 4.5, h = 5.0);
        translate([0, 0, -1]) cylinder(d = 1.8, h = 5.0);
      }
}

// ---------------- 装配预览 ----------------
module assembly() {
  color("SlateGray", 0.92) base();
  color("LightSteelBlue", 0.85) translate([0, 0, IH + 38]) lid();

  // 电池盒示意
  color("Goldenrod") translate([batt_x0, batt_y0, 0.5]) cube(batt);

  // Seengreat Solar Energy Manager C 示意（黑板 + 端子）
  color("#222222") translate([sg_x0, sg_y0, sg_standoff_h]) cube([sg_w, sg_d, sg_t]);
  color("Silver")  translate([sg_x0 + 10, sg_y0 + 3, sg_standoff_h + sg_t]) cube([14, 13, 7]); // USB-A OUT 示意
  color("DimGray") translate([sg_x0 + 2, sg_y0 + 26, sg_standoff_h + sg_t]) cube([9, 10, 10]); // 3.5mm 端子示意

  // 底板 v2.7 示意
  color("ForestGreen") translate([pcb_x0, pcb_y0, pcb_standoff_h]) cube([pcb_w, pcb_d, pcb_t]);
  // ESP32 DevKit V1（天线朝 +Y 顶墙）
  color("#1E1E1E") translate([pcb_x0 + 9.5, pcb_y0 + 11, pcb_standoff_h + pcb_t]) cube([28.3, 51.5, 16]);
  // J13 水泵 USB-A 座 & J8
  color("Silver") for (x = [50, 68])
    translate([pcb_x0 + x - 6.5, pcb_y0 - 1, pcb_standoff_h + pcb_t]) cube([13, 14, 7]);
}

// ---------------- 仅底盒内部俯视预览 ----------------
module interior() {
  color("SlateGray", 0.95) base();
  color("Goldenrod") translate([batt_x0, batt_y0, 0.5]) cube(batt);
  color("#222222") translate([sg_x0, sg_y0, sg_standoff_h]) cube([sg_w, sg_d, sg_t]);
  color("ForestGreen") translate([pcb_x0, pcb_y0, pcb_standoff_h]) cube([pcb_w, pcb_d, pcb_t]);
  color("#1E1E1E") translate([pcb_x0 + 9.5, pcb_y0 + 11, pcb_standoff_h + pcb_t]) cube([28.3, 51.5, 16]);
  color("Silver") for (x = [50, 68])
    translate([pcb_x0 + x - 6.5, pcb_y0 - 1, pcb_standoff_h + pcb_t]) cube([13, 14, 7]);
}

if (part == "base") base();
else if (part == "lid") lid();
else if (part == "interior") interior();
else assembly();

// ---------------- 几何自检断言 ----------------
for (h = bottom_holes) {
  assert(abs(h[1] - mid_boss_x) > pg7_d/2 + boss_r + 3, str("底墙孔 ", h[0], " 太靠近中间螺丝柱"));
  assert(h[1] - pg7_d/2 > 6, str("底墙孔 ", h[0], " 太靠近左壁"));
  assert(IW - (h[1] + pg7_d/2) > 6, str("底墙孔 ", h[0], " 太靠近右壁"));
}
for (i = [0 : len(bottom_holes) - 2]) {
  assert(bottom_holes[i+1][1] - bottom_holes[i][1] >= 22, "底墙 PG7 间距不足（需留拧螺母空间 ≥22mm）");
}
assert(pg7_z - pg7_d/2 >= 8, "PG7 离底面太近");
assert(IH - (pg7_z + pg7_d/2) >= 9, "PG7 离盒口太近");
assert(sg_x0 - (batt_x0 + batt[0]) >= 4, "电池位与电源板间距太小");
assert(pcb_x0 - (sg_x0 + sg_w) >= 5, "电源板与主板间距太小");
assert(ID - (pcb_y0 + 67.5 + 9.5) >= 8, "ESP32 天线离顶墙净空不足");
assert(oled_pos[0] - oled_recess[0]/2 > pcb_x0 + 38, "OLED 窗口与 ESP32 模块水平重叠");

echo(str("v2 外壳外形 ", OW, " x ", OD, " x ", OH + lid_t, " mm（不含螺丝柱/挂耳）；内腔 ", IW, " x ", ID, " x ", IH, " mm"));
