# OmicFlow 0.2 桌面版快速开始

将 Windows x64 压缩包解压到本机目录，双击 `OmicFlow.exe`。桌面界面使用 Microsoft Edge WebView2 Runtime。在首页选择一个科研文件夹，或新建项目。

## 本机先做一次调研

在对话框发送 `检索文献：graph neural networks` 可通过 Crossref 查找公开书目和 DOI。在「设置 → 模型与服务」选好模型后，可用 `调研文献：graph neural networks` 做多轮检索。Windows 本机还可以用「整理此项目文献」盘点项目文件。联网书目检索需要能访问 Crossref。

## 连接 Linux 服务器

1. 准备 Windows OpenSSH 客户端和可用的 SSH 主机别名。先在 PowerShell 用 `ssh 主机别名` 确认主机指纹，并确保该账号支持非交互认证。
2. 在 Linux 上准备 Python 3 和 tmux。将包内 `remote/` 目录中的四个 Python 文件一起放到远端账号的 `~/remote/`。若部署在其他位置，在「添加服务器」中填写实际的辅助程序路径。使用已有且该账号可读的实验工作目录。
3. 在工作台添加一台或多台服务器。等到采样正常，在对话框发送 `在所有服务器的 /srv/experiment 先盘点实验文件，再检查磁盘用量`，将示例路径替换为实际路径。各台服务器的终端在同一窗口分栏显示。

## 重启后核对任务

在侧栏「任务」选择目标目录和任务编号，或点击对话回执上的「回放」。每条状态变化都能定位到步骤、主机、目录和操作编号。查看第二步的登记、排队和启动时间，可以核对它何时获准执行。收到待核实的回执时，桌面仍使用原操作编号查询。

在对话框中也可发送 `任务列表`、`任务回放 <编号>`、`任务回放 <编号> 第2页` 或 `任务结果 <编号>`。清空操作如果按工作台规则删除了已结束的作业，它的回放也会一同清理。升级前已有的作业从旧版最后保存的状态开始显示。

## 一项研究同时查文献和实验指标

在项目工作台添加两台 Linux 服务器，准备各自实验目录中的 `metrics.csv`。从「任务示例 → 跨节点研究」填入草稿，替换为实际的主机别名和路径，例如：

```text
跨节点研究：graph neural network benchmarks
node-a /srv/experiments/baseline
node-b /data/graph model
```

Windows 本机按文献设置向 Crossref 检索，两个 Linux 分支分别在自己的 tmux 作业里读取指标。已登记的节点离线时，本机可以先交付书目，远端分支会等待原节点恢复。点击对话回执的「研究计划」可查看依赖、运行状态、DOI 和实验统计。在对话里发送 `任务结果` 或 `任务结果 <编号>` 也能查看已取得的证据。

重开桌面后从侧栏「任务」返回原计划。目录、辅助程序、操作编号与回执一起用于核实指标来源。某个分支失败时，其余分支的资料仍可查看。对比两台服务器的统计值前，需要先核实数据集、划分、单位和平均方式。

## 从源码构建便携包

在 Windows x64 上准备 Rust 的 MSVC x64 工具链、Visual Studio C++ 构建工具、Windows SDK 和 WebView2 Runtime。在仓库根目录运行下列 PowerShell 命令。`tauri/custom-protocol` 将桌面资源嵌入可执行文件，解压后的程序可以直接打开项目首页。

```powershell
cargo build --release --locked --target x86_64-pc-windows-msvc -p kagent-desktop --features tauri/custom-protocol
.\apps\desktop\package-windows.ps1 -Executable .\target\x86_64-pc-windows-msvc\release\kagent-desktop.exe
```

打包脚本核对可执行文件的架构、产品名和版本，输出 `target/OmicFlow-0.2.0-windows-x64.zip` 及 SHA-256。包内含 `OmicFlow.exe`、本指南及 `remote/` 中的四个辅助脚本。
