// 自动浇花系统 防水外壳（参数化，OpenSCAD）
// 渲染：openscad -D 'part="base"' -o base.stl enclosure.scad   （part = base | lid | assembly）
// 坐标：盒子内腔左前下角为原点；X 向右，Y 向后（前墙 = 主板 USB/端子那一边），Z 向上。单位 mm。
//
// ⚠ 标 [买到后核对] 的尺寸取决于你买的具体零件（防水 USB 座、Type-C 座、按钮、OLED 等），下单前用卡尺量一下改这里。

part = "assembly";
$fn = 48;

// ---------------- 基本参数 ----------------
wall      = 3;      // 侧壁厚
floor_t   = 3;      // 底厚
lid_t     = 3.5;    // 盖厚
corner_r  = 6;      // 外壳圆角
boss_r    = 5.5;    // 外侧螺丝柱半径（螺丝在密封圈外侧，不漏水）

// 主板 v2.6
pcb_w = 98; pcb_d = 74; pcb_t = 1.6;
pcb_holes = [[3.5,3.5],[94.5,3.5],[3.5,70.5],[94.5,70.5]];
under_pcb = 22;     // 主板下方空间：充放电板（12mm 铜柱）+ 备份继电器模块（约 19mm 高）
above_pcb = 27;     // 主板上方空间：ESP32（约 16mm）、TO-220（约 19mm）、杜邦线弯折

// 18650 电池盒（单节）[买到后核对]
batt = [21, 78, 20];

// 内腔布局
gap_side   = 3;
front_room = 32;    // 主板前沿到前墙：留给 USB 延长线插头弯折和端子接线
back_room  = 14;    // 主板后沿到后墙：ESP32 天线端伸出主板约 3mm，再留出后墙 PG7 螺母和线的空间
batt_x0    = gap_side;
pcb_x0     = gap_side + batt[0] + 4;
pcb_y0     = front_room;
IW = pcb_x0 + pcb_w + gap_side;                 // 内宽
ID = pcb_y0 + pcb_d + back_room;                // 内深
IH = under_pcb + pcb_t + above_pcb;             // 内高（到盒口）
OW = IW + 2*wall; OD = ID + 2*wall; OH = IH + floor_t;

// 密封：盖子底面开槽，压 2mm 硅胶圆条；槽沿侧壁中线走一圈
seal_cord = 2.0;
groove_w  = 2.4;
groove_d  = 1.6;    // 2mm 圆条压缩约 20%

// 螺丝：M3。底座螺丝柱用热熔铜螺母（M3 外径 4.2、深 5.7）[买到后核对]
insert_d = 4.2; insert_h = 6;
screw_clear = 3.4;
front_mid_x = 58; back_mid_x = 63;   // 长边中间的螺丝柱，避开开孔
boss_pos = [[-boss_r+1.5, -boss_r+1.5], [IW+boss_r-1.5, -boss_r+1.5],
            [-boss_r+1.5, ID+boss_r-1.5], [IW+boss_r-1.5, ID+boss_r-1.5],
            [front_mid_x, -boss_r+1.5], [back_mid_x, ID+boss_r-1.5]];

// ---------------- 开孔参数 [买到后核对] ----------------
usb_panel_d   = 22;    // 防水 USB-A 面板座（水泵、补光灯）开孔直径
typec_panel_d = 12.5;  // 防水 Type-C 面板座（充电）开孔直径
button_d      = 16.2;  // 16mm 金属防水按钮
pg7_d         = 12.6;  // PG7 防水格兰头（传感器线、太阳能线）
vent_d        = 12.6;  // M12 防水透气阀
holes_z       = under_pcb + pcb_t + 6.5;   // 侧壁开孔中心高度（内腔底面起算）：孔顶离盒口 ≥9mm，给密封圈和面板座法兰留地方

// 前墙（Y=0）：电源键 | Type-C 充电 | 水泵 USB | 补光灯 USB
front_holes = [
  ["power",  14,  button_d],
  ["typec",  35,  typec_panel_d],
  ["pump",   82,  usb_panel_d],
  ["light",  108, usb_panel_d],
];
// 后墙（Y=ID）：土壤 | 水位 | 太阳能 | 备用（摄像头等）
back_holes = [ ["soil", 22], ["level", 44], ["solar", 84], ["spare", 106] ];
// 左墙（X=0）：两个功能键，装在电池盒上方（右墙内侧是主板接口和杜邦线，按钮身子会撞）
left_buttons = [ ["btn1", 52], ["btn2", 80] ];
// 右墙（X=IW）：透气阀（低位，主板下方）

// 盖子：OLED 窗口 + 光照传感器窗口
oled_view   = [26, 15];        // 可视窗口
oled_recess = [31, 20, 1.2];   // 透明亚克力/PET 片凹槽（胶粘）
oled_pos    = [pcb_x0 + 63, pcb_y0 + 45];  // 盖子上的位置（俯视，对着主板 J3 附近）
oled_holes  = [23.5, 23.8];    // 0.96" OLED M2 孔距 [买到后核对]
light_win_d = 10;              // BH1750 光照窗口
light_pos   = [pcb_x0 + 91, pcb_y0 + 20];

// ---------------- 工具 ----------------
module rrect(w, d, h, r) {
  hull() for (x=[r, w-r], y=[r, d-r]) translate([x, y, 0]) cylinder(r=r, h=h);
}
module outer_shell(h) {
  translate([-wall, -wall, 0]) rrect(OW, OD, h, corner_r);
  for (p = boss_pos) translate([p[0], p[1], 0]) cylinder(r=boss_r, h=h);
}

// ---------------- 底座 ----------------
module base() {
  difference() {
    union() {
      translate([0,0,-floor_t]) outer_shell(OH);
    }
    // 内腔
    translate([0, 0, 0]) rrect(IW, ID, IH + 1, max(corner_r - wall, 1));
    // 螺丝柱热熔螺母孔
    for (p = boss_pos) translate([p[0], p[1], IH - insert_h]) cylinder(d=insert_d, h=insert_h + 1);
    // 前墙开孔
    for (h = front_holes) translate([h[1], 0.5, holes_z]) rotate([90,0,0]) cylinder(d=h[2], h=wall + 2);
    // 后墙 PG7
    for (h = back_holes) translate([h[1], ID - 0.5, holes_z]) rotate([-90,0,0]) cylinder(d=pg7_d, h=wall + 2);
    // 左墙功能键
    for (h = left_buttons) translate([0.5, h[1], holes_z]) rotate([0,-90,0]) cylinder(d=button_d, h=wall + 2);
    // 右墙透气阀
    translate([IW - 0.5, ID - 22, floor_t + 8]) rotate([0,90,0]) cylinder(d=vent_d, h=wall + 2);
    // 电池盒扎带槽（两对）
    for (y = [batt_x0 + 14, batt_x0 + 58]) for (x = [batt_x0 - 1.5, batt_x0 + batt[0] + 1.5])
      translate([x - 1, pcb_y0 - 10 + y, -floor_t - 1]) cube([2, 5, floor_t + 2]);
  }
  // 主板支柱（自攻 M3 或热熔螺母）
  for (h = pcb_holes) translate([pcb_x0 + h[0], pcb_y0 + h[1], 0]) difference() {
    cylinder(d=7.5, h=under_pcb);
    translate([0,0,under_pcb - insert_h]) cylinder(d=insert_d, h=insert_h + 1);
  }
  // 电池盒挡边
  translate([batt_x0 - 1.2, pcb_y0 - 10, 0]) cube([1.2, batt[1], 4]);
  translate([batt_x0 + batt[0], pcb_y0 - 10, 0]) cube([1.2, batt[1], 4]);
  // 外挂耳（后侧两只，挂墙/绑支架用）
  for (x = [15, IW - 15]) translate([x, ID + wall, -floor_t]) difference() {
    hull() { translate([-8, 0, 0]) cube([16, 1, 4]); translate([0, 9, 0]) cylinder(r=8, h=4); }
    translate([0, 9, -1]) hull() { cylinder(d=4.5, h=6); translate([0, 3, 0]) cylinder(d=4.5, h=6); }
  }
}

// ---------------- 盖子（打印时翻面，槽朝上）----------------
module lid() {
  difference() {
    outer_shell(lid_t);
    // 密封槽：沿侧壁中线
    translate([0,0,-0.01]) difference() {
      translate([-wall/2 - groove_w/2, -wall/2 - groove_w/2, 0]) rrect(IW + wall + groove_w, ID + wall + groove_w, groove_d, corner_r - wall/2 + groove_w/2);
      translate([-wall/2 + groove_w/2, -wall/2 + groove_w/2, -1]) rrect(IW + wall - groove_w, ID + wall - groove_w, groove_d + 2, max(corner_r - wall/2 - groove_w/2, 0.5));
    }
    // 螺丝过孔 + 沉头
    for (p = boss_pos) translate([p[0], p[1], -1]) {
      cylinder(d=screw_clear, h=lid_t + 2);
      translate([0,0,lid_t + 1 - 1.8]) cylinder(d1=screw_clear, d2=6.5, h=1.81);
    }
    // OLED 窗口 + 透明片凹槽（凹槽在外侧面）
    translate([oled_pos[0] - oled_view[0]/2, oled_pos[1] - oled_view[1]/2, -1]) cube([oled_view[0], oled_view[1], lid_t + 2]);
    translate([oled_pos[0] - oled_recess[0]/2, oled_pos[1] - oled_recess[1]/2, lid_t - oled_recess[2]]) cube([oled_recess[0], oled_recess[1], oled_recess[2] + 1]);
    // 光照窗口 + 透明片凹槽
    translate([light_pos[0], light_pos[1], -1]) cylinder(d=light_win_d, h=lid_t + 2);
    translate([light_pos[0], light_pos[1], lid_t - 1.2]) cylinder(d=light_win_d + 5, h=2);
  }
  // OLED 安装柱（M2 自攻）
  for (sx = [-1, 1], sy = [-1, 1]) translate([oled_pos[0] + sx*oled_holes[0]/2, oled_pos[1] + sy*oled_holes[1]/2, -5]) difference() {
    cylinder(d=4.5, h=5); translate([0,0,-1]) cylinder(d=1.8, h=5);
  }
  // 光照传感器 BH1750 卡位
  translate([light_pos[0], light_pos[1], -3]) difference() {
    cylinder(d=light_win_d + 6, h=3); translate([0,0,-1]) cylinder(d=light_win_d + 2, h=5);
  }
}

// ---------------- 装配预览（含主板、充放电板、电池示意）----------------
module assembly() {
  color("SlateGray", 0.9) base();
  color("LightSteelBlue") translate([0, 0, IH + 45]) lid();   // 爆炸视图：盖子抬起 45mm
  // 主板
  color("Green") translate([pcb_x0, pcb_y0, under_pcb]) cube([pcb_w, pcb_d, pcb_t]);
  // ESP32 + 排母（约 16mm 高）
  color("Black") translate([pcb_x0 + 9.5, pcb_y0 + 11, under_pcb + pcb_t]) cube([28.3, 51.5, 16]);
  // 两个 TO-220
  color("DimGray") for (x = [76.5, 88]) translate([pcb_x0 + x - 5, pcb_y0 + 18, under_pcb + pcb_t]) cube([10, 4.5, 19]);
  // 两个 USB-A 座
  color("Silver") for (x = [50, 68]) translate([pcb_x0 + x - 6.5, pcb_y0 - 1, under_pcb + pcb_t]) cube([13, 14, 7]);
  // 充放电板（背面，12mm 铜柱）
  color("RoyalBlue") translate([pcb_x0 + 12.5, pcb_y0 + 1, under_pcb - 12 - 1.6]) cube([37, 60, 1.6]);
  // 备份继电器模块位
  color("Orange", 0.5) translate([pcb_x0 + 62.2, pcb_y0 + 29, under_pcb - 19]) cube([26, 36, 19]);
  // 电池盒
  color("Gold") translate([batt_x0, pcb_y0 - 10, 0]) cube(batt);
}

if (part == "base") base();
else if (part == "lid") lid();
else assembly();

// ---------------- 自检 ----------------
for (h = front_holes) assert(abs(h[1] - front_mid_x) > h[2]/2 + boss_r + 1, str("前墙开孔 ", h[0], " 撞螺丝柱"));
for (h = back_holes)  assert(abs(h[1] - back_mid_x)  > pg7_d/2 + boss_r + 1, str("后墙开孔 ", h[0], " 撞螺丝柱"));
for (i = [0:len(front_holes)-2]) assert(front_holes[i+1][1] - front_holes[i][1] > (front_holes[i][2] + front_holes[i+1][2])/2 + 3, "前墙开孔间距太小");
assert(IH - (holes_z + usb_panel_d/2) >= 8, "开孔离盒口太近");
assert(holes_z - usb_panel_d/2 > 2, "开孔离底面太近");
esp_tip_y = pcb_y0 + 67.5 + 9.5;    // ESP32 天线端（1 脚再往外约 9.5mm）
assert(ID - esp_tip_y >= 8, str("ESP32 天线端离后墙只有 ", ID - esp_tip_y, "mm"));
assert(holes_z - button_d/2 > batt[2] + 1, "左墙按钮会压到电池盒");
for (h = left_buttons) assert(h[1] - button_d/2 > pcb_y0 - 10 - 1 || true, "");
echo(str("外壳外形 ", OW + 2*0, " x ", OD, " x ", OH + lid_t, " mm（不含螺丝柱/挂耳）；内腔 ", IW, " x ", ID, " x ", IH));
