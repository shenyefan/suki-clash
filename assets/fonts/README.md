# 旗帜字体

Suki Flag Emoji 由 Twemoji Mozilla v0.7.0 裁剪而成，仅保留 U+1F1E6..U+1F1FF 区域指示字符及其国家／地区旗帜组合规则和彩色图层。海盗旗、彩虹旗、跨性别旗和标签旗帜等其他 Emoji 完整交给系统字体，不保留黑白旗、ZWJ、变体选择符或其他组成字符。全部平台把它设为正文和编辑器的首选字体，仅注册到应用进程，不安装系统字体。原始名称、复制及搜索内容保持不变。

- 来源：https://github.com/mozilla/twemoji-colr/releases/tag/v0.7.0
- 原始文件：https://github.com/mozilla/twemoji-colr/releases/download/v0.7.0/Twemoji.Mozilla.ttf
- 初次获取日期：2026-11-07；2026-12-04 使用同一上游版本重建，仅保留国家／地区区域指示字符。保留码位以 `packaging/flag_font.py` 为准；为基础字形补充由同一彩色图层组成的复合轮廓，以提供 GPUI/DirectWrite 所需的非空绘制范围。
- 制作工具：Mozilla Foundation；图形设计：Twitter Twemoji。
- 许可：[代码 Apache 2.0 与图形 CC BY 4.0](Twemoji-LICENSE.md)。

重建：`python3 packaging/flag_font.py /path/to/Twemoji.Mozilla.ttf assets/fonts/flags.ttf`，需要 `fonttools==4.68.0`。

2026-11-07 检查：Windows 11 Parallels x64 GPUI 检查程序中，香港、日本、美国、新加坡、德国、英国、台湾、中国旗帜显示彩色图形，中英文、数字、其他 Emoji、Input 和 Select 正常回退。编辑器回退、macOS、Linux 与 Windows ARM64 尚未在正式应用中实机检查。原始名称、复制、搜索及内核请求不改写。

2026-12-04：临时诊断程序通过 GPUI Fast 原生 Windows 文本引擎确认：国家旗帜由内嵌字体合成单个彩色字形；海盗旗、彩虹旗和跨性别旗回退到系统 Emoji 字体，各自保留单个彩色字形。该检查没有启动代理应用或修改系统网络。
