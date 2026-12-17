# TwinSend

TwinSend 是基于 [BIShare 2.9.5](https://github.com/BIShare-project/bishare-flutter/commit/b498d734ee9d6ef5a6089cc12a7e607d4eeb84d5) 的独立局域网传输原型，集成 [LocalSend 的 Rust 核心](https://github.com/localsend/localsend/tree/c9c3e3fc01fbf96a835838b067a30f51787344bc/packages/core)。Windows x64 和 Android 共用同一套任务、协议和断点处理代码。

**需要断点续传时，收发两端都使用 TwinSend 并选择 TwinSend / BIShare。** 对方使用 LocalSend 时，选择 LocalSend。每次发送一个文件，收件方需要确认。建议在可信局域网使用，设备显示名可以被冒用，BIShare 通道没有配对验证，文件名和大小等元数据会在局域网上明文传送。

## 使用

1. Windows 解压到同一目录后运行 `TwinSend.exe`。Android 安装原型 APK，支持 Android 8.0 及以上的 ARM64 和 x86‑64 设备。
2. 点选发现的设备，或输入对方的 IP 和端口。TwinSend 默认使用 TCP 58317，兼容 LocalSend 的监听端口为 TCP 53318。向原版 LocalSend 发送时默认连接 53317。设备发现使用 UDP 48318 和 LocalSend 的 53317。
3. 选取文件，接收端核对设备和文件后点“接收”。Windows 也支持把单个文件拖到窗口。Windows 的收件目录为 `%USERPROFILE%\Downloads\TwinSend`。Android 在应用内保存，点“另存为”导出到系统文件夹。卸载前请导出需要保留的文件。
4. 两端中断后重新打开应用，确保对方的 IP 和端口没变。发送方在原记录上点“继续发送”，接收方再次确认。重新选择文件会产生新任务。LocalSend 通道中断后从头重发。

建议在前台传输。Android 发送前会将选择的文件复制到私有目录以便重启后继续读取，须留出一份文件大小的空间。成功后释放副本。Windows 直接读取原路径。源文件有改动时应新建任务。

## 技术范围

| 模块 | 当前行为 |
| --- | --- |
| BIShare 通道 | 直接链接 `rust/bishare-protocol`，复用 X25519 与 AES-GCM 分块加密。使用 TCP v1 的 info、prepare、upload 和偏移量协商。只接受加密上传。 |
| LocalSend 通道 | 调用原始 Rust 核心的 v2 HTTPS 客户端、服务端和发现组件。与原版共用组播端口时可能无法自动发现，仍可手动输入地址。 |
| 断点 | 本地任务与身份持久化，重连重新协商密钥。接收方累计约 4 MiB 或经过约一秒后先同步完整块，再记录偏移量。中断后截掉未提交尾部，复用已提交部分。 |
| 完整性 | TwinSend 的 BIShare 任务在首次发送前生成 SHA‑256，接收方在交付前核对长度和摘要。Windows 收件目录需支持硬链接，例如 NTFS。重名时自动另取文件名。 |
| 体积 | 原生 WPF 和 Java 客户端只打包所需的引擎、界面及许可证。没有 Flutter 运行时、WebRTC、云中继或账号服务。 |

原型只覆盖单文件前台传输。尚未实现多文件批量、目录传输、PIN、后台常驻和地址变更后的自动续传。未对上游正式客户端的每个版本做兼容性认证。

## 构建与验证

代码入口在 [lite](lite)，保留的上游 Flutter 工程不参与这个原型的构建。建议在 Windows x64 的 Visual Studio 开发者 PowerShell 中执行。需要 Rust stable MSVC、Windows SDK、.NET Framework 4.8 和 Python 3.11 或更新版本。Android 还需要 JDK 21、SDK Platform 35、Build Tools 35.0.1 和 NDK 25.1.8937393，并设置 `JAVA_HOME` 和 `ANDROID_HOME`。

```powershell
.\lite\tools\windows.ps1
rustup target add aarch64-linux-android x86_64-linux-android
python lite/tools/android.py
```

产物位于 `lite/build/TwinSend-win-x64.zip` 与 `lite/build/TwinSend-android.apk`。构建脚本默认在用户目录 `.android/twinsend` 生成本地原型签名，可用 `TWINSEND_KEYS` 指定私有目录。请勿上传该目录。覆盖安装须用相同签名。

```powershell
cargo test --locked --release --lib --manifest-path lite/engine/Cargo.toml
cargo build --locked --release --bin driver --manifest-path lite/engine/Cargo.toml
python lite/tools/restart.py lite/engine/target/release/driver.exe
```

若设置了 `CARGO_TARGET_DIR`，将最后一条命令中的路径改为对应的 `release/driver.exe`。该测试生成随机文件，强制结束两个独立的传输进程，重启后核验非零偏移、SHA‑256、同名保护以及两条通道的完整传输。

## 归档和许可

[上游提交、Git 引用和比对方法](lite/UPSTREAMS.md) · [BIShare 原始说明](https://github.com/BIShare-project/bishare-flutter/blob/b498d734ee9d6ef5a6089cc12a7e607d4eeb84d5/README.md) · [Apache-2.0](LICENSE) · [NOTICE](NOTICE)

TwinSend 由独立项目维护，不代表 BIShare 或 LocalSend 官方。
