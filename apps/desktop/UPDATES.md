# 桌面发布与应用内更新

「设置 → 软件更新」显示当前桌面版本。配置了发布通道的构建可以检查新版、查看发布说明、下载验签，并由用户启动安装。开启「启动时检查更新」后，每次启动首次进入工作台会检查一次。源码开发构建默认没有发布通道，打开页面只读取本机版本和配置状态。

## 启用正式发布通道

1. 发布方准备自己的 HTTPS 发布清单地址和 Tauri 更新签名密钥。在构建环境中保管私钥，将更新公钥内容嵌入客户端。使用 Tauri CLI 2.12.0 或更新的 2.x 版本，`tauri build` 会将版本号写入受签名保护的元数据。[CLI 2.12.0 发行说明](https://github.com/tauri-apps/tauri/releases/tag/tauri-cli-v2.12.0) · [Tauri 更新签名](https://v2.tauri.app/plugin/updater/)
2. 在 `apps/desktop` 目录使用 `cargo tauri build --config release.conf.json` 构建。下列合并配置以 Windows NSIS 为例，发布前将示例版本、地址和公钥替换为发布方自己的值。签名时使用 CLI 的 `TAURI_SIGNING_PRIVATE_KEY`，有口令时还需提供 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。每次发行需提高应用版本。

   ```json
   {
     "version": "0.2.0",
     "bundle": {
       "active": true,
       "targets": ["nsis"],
       "createUpdaterArtifacts": true
     },
     "plugins": {
       "updater": {
         "endpoints": ["https://releases.example.org/kagent/latest.json"],
         "pubkey": "<Tauri 更新公钥的完整内容>",
         "requireSignedVersion": true
       }
     }
   }
   ```

3. 先上传构建生成的 Windows 安装包，随后发布清单。静态清单的 `platforms.windows-x86_64.url` 指向对应安装包的 HTTPS 地址，`signature` 填入它的 `.sig` 文件内容。`version` 与安装包的签名版本一致，`notes` 用于展示发布说明。其他架构分别填写实际生成的目标产物。[发布清单格式与平台键](https://v2.tauri.app/plugin/updater/#static-update-server-json)
4. 用上一版已内置相同信任公钥和通道地址的桌面端检查。预期流程为看到新版、下载并校验签名、手动点安装。Windows 安装会关闭桌面，请先保存草稿。当前有科研对话在处理时，等待它结束即可继续安装。已下载的安装包暂存在当前进程，重开程序后需再次检查和下载。

## 实现及验证

前端仅提交用户正在查看的版本号，由 Rust 持有候选发布及其已验签的数据。检查、下载或校验失败时页面显示诊断；未经验证的数据无法进入安装步骤。Rust 回归使用回环发布清单和一次性测试签名，覆盖有效载荷、篡改内容、缺签名、清单与签名版本不匹配。桌面交互回归覆盖检查、失败重试和手动安装交接。[更新服务](src/updates.rs) · [签名与版本回归](src/updates/tests.rs)

界面分步操作借鉴 Wisp Science 对应用更新和在途工作的处理。Kagent 的 Windows 安装交接使用 Tauri 官方更新器。[Wisp Science v1.24.0 更新设计](https://github.com/xuzhougeng/wisp-science/blob/c99d24a6de0d8b59cd7a1954b636ee07b5f41e01/docs/app-updates.md#L3-L24) · [Tauri 更新器实现](https://github.com/tauri-apps/plugins-workspace/blob/128190689dbe59b59d344e01bf07b00862aa3791/plugins/updater/src/updater.rs#L891)
