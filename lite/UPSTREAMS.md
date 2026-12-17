# 原始项目与归档引用

| 项目 | 原始提交 | TwinSend 仓库内的 Git 引用 | 复用边界 |
| --- | --- | --- | --- |
| [BIShare](https://github.com/BIShare-project/bishare-flutter) | [b498d734ee9d6ef5a6089cc12a7e607d4eeb84d5](https://github.com/BIShare-project/bishare-flutter/commit/b498d734ee9d6ef5a6089cc12a7e607d4eeb84d5) | [upstream/bishare-2.9.5](https://github.com/CastleYu/TwinSend/tree/upstream/bishare-2.9.5) | 基线直接以该提交为父提交。编译复用 `rust/bishare-protocol`，按其 TCP v1 流程实现传输与接收授权。 |
| [LocalSend](https://github.com/localsend/localsend) | [c9c3e3fc01fbf96a835838b067a30f51787344bc](https://github.com/localsend/localsend/commit/c9c3e3fc01fbf96a835838b067a30f51787344bc) | [upstream/localsend-c9c3e3f](https://github.com/CastleYu/TwinSend/tree/upstream/localsend-c9c3e3f) | `lite/vendor/localsend` 取自该提交的 `packages/core`，另附仓库根目录的 LICENSE。启用了 discovery、HTTP、加密和组播，未启用 WebRTC。 |

两个 `refs/tags/upstream/*` 都直接指向原始提交。LocalSend 保留独立历史。原始标签用于对照源码，不是 TwinSend 的发行版本。BIShare 2.9.5 是应用版本，仓库内协议库有单独的版本号。

```powershell
git fetch origin --tags
git rev-parse upstream/bishare-2.9.5 upstream/localsend-c9c3e3f
git diff --stat upstream/bishare-2.9.5 baseline/windows-android-v0.1.0
git diff upstream/localsend-c9c3e3f:packages/core baseline/windows-android-v0.1.0:lite/vendor/localsend
```

最后一条命令用于核对 LocalSend 副本，预期差异是额外的许可证文件。两个上游均按 Apache-2.0 保留许可和归属信息。项目名称及标志归各自权利人所有。详见 [LICENSE](../LICENSE)、[NOTICE](../NOTICE) 与 [BIShare 商标说明](../TRADEMARKS.md)。
