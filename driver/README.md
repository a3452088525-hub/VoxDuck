# VoxDuck Virtual Audio Driver（自编译独立虚拟声卡指南）

如果你想让 VoxDuck 完全脱离第三方虚拟音频线（如 VB-Cable / MIXLINE），拥有系统设备列表中独立显示的 **`VoxDuck Virtual Mic`** 虚拟麦克风/扬声器，可以基于微软官方开源的 **Windows Driver Samples — `SysVAD`（Simple Audio Sample）** 编译一个专属于 VoxDuck 的虚拟音频驱动。

## 架构原理

```
[你的物理麦克风] ──┐
                   ├──▶ VoxDuck Rust 混音引擎 ──▶ VoxDuck Virtual Speaker (Render)
[VoxDuck 播音音效] ─┘                                         │ (内核环回)
                                                              ▼
                                                VoxDuck Virtual Mic (Capture) ──▶ Oopz / KOOK / Discord
```

## 编译步骤（Windows 11 + WDK）

1. 安装 **Visual Studio 2022（含 C++ 桌面开发）** 与匹配版本的 **Windows Driver Kit (WDK)**。
2. 克隆微软官方驱动示例仓库：
   ```powershell
   git clone https://github.com/microsoft/Windows-driver-samples.git
   ```
3. 打开 `Windows-driver-samples\audio\sysvad\sysvad.sln`，保留 `TabletAudioSample` / `SimpleAudioSample` 中的虚拟 Render + Capture 环回端点，将 INF 中的设备显示名改为 `VoxDuck Virtual Audio`。
4. 选择 `Release | x64` 编译生成 `voxduck_vad.sys`、`voxduck_vad.inf`、`voxduck_vad.cat`。

## 安装与签名说明

- **无商业 WHQL 证书（个人自用 / 开发者）**：
  1. 以管理员权限开启 Windows 测试签名模式并重启：
     ```powershell
     bcdedit /set testsigning on
     ```
  2. 使用自签测试证书签名 `.cat` 后，运行：
     ```powershell
     pnputil /add-driver voxduck_vad.inf /install
     ```
  3. **兼容性提示**：绝大多数日常软件、单机游戏与常规联机游戏在测试签名模式下均可正常运行；仅部分强内核反作弊竞技游戏（如 Vanguard、EAC/BattlEye 特定严格策略）会要求关闭测试模式，此类场景可随时用 `bcdedit /set testsigning off` 恢复并改用 README 中的 **方案 A（VB-Cable）**。
- **公开发布给所有玩家**：需申请 EV 代码签名证书并通过 Microsoft Partner Center Hardware Dashboard 提交 Attestation Signing。
