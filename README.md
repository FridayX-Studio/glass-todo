# Glass Todo

常驻 Windows 桌面右下角的极简待办清单，玻璃质感，占用内存尽量少。

用 Rust + [Slint](https://slint.dev) 编写，不带浏览器内核；窗口背景用 Windows 系统的 Acrylic 模糊。

> 目前是原型：只有主窗口，数据是示例数据，还不会保存。

## 下载

在 [Releases](../../releases) 下载 `glass-todo.exe`，直接运行。

最新的开发版在 [Actions](../../actions) 里每次构建的 Artifacts 中。

## 功能（计划）

- 三个分类：紧急 / 待办 / 长期
- Markdown 勾选列表（`- [ ]`），支持一层子项
- 完成的事项当天划线保留，第二天移进历史
- 历史按名称、按时间查询
- 开机自启、全局快捷键、托盘图标、拖拽排序、撤销

完整计划见 [PLAN.md](PLAN.md)。

## 编译

```
cargo build --release
```

需要 Rust 1.95 以上。

## 许可

GPL-3.0
