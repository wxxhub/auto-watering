fn main() {
    // 把 esp-idf-sys 构建脚本产出的 cfg/link 参数转发给本 crate 的编译
    embuild::espidf::sysenv::output();
}
