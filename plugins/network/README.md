# 网络速度

适用于 Windows x64 的 NodeLane Island 0.4.13 或更高版本。默认跟随 Windows 主出口，也可以直接在悬浮岛上选择要统计的网卡。

## 在悬浮岛上选择

1. 点击岛上的网速，在展开面板点「选网卡」。
2. 在同一屏勾选一张或多张网卡，勾选立即生效。列表打开后位置固定，点刷新重新识别。再次打开时已选项排在前面。
3. 点「完成」查看详情。收起再展开同样有效。取消最后一张或点「自动」恢复按系统主出口计量。

手动模式在紧凑态显示选中网卡的合计。展开后顶栏左侧显示已选网卡和在线数量，中间是系统出口 IP、国家或地区和刷新按钮，右侧是合计网速。滚动只切换下方指标，每个信息页同时列出所有选中的网卡。蓝色表示上传，绿色表示下载。

| 信息页 | 每张网卡的数据 |
| --- | --- |
| 实时网速 | 本机地址、连接状态、上传和下载速率 |
| 近 24 小时 | 每小时收发柱状图、上传量、下载量和合计 |
| 累计流量 | 起始日期、收发合计、累计上传和下载 |
| 近 30 次采样 | 上传和下载曲线、各自的峰值 |
| 网卡连接 | 链路速度、下行占用、上传和下载均速 |

设置页保留紧凑样式和速度单位。切换网卡不改变 Windows 路由。外网 IP 按系统出口查询，和原版一样在展开时访问 Cloudflare 的 trace 服务。勾选 VPN、隧道及其承载网卡可能重复计量同一份数据。

## 统计规则

- 每秒读取字节计数。首个样本、切换接口、地址或网络变化、重连和计数下降时先建立基线。其他网卡各自计量。
- 自动模式只计主出口，手动模式只计所选网卡。断开时留在列表，恢复后重新采样。已选项和历史通过网卡标识匹配。
- 全局历史沿用原版 network-traffic.bin。逐卡统计从本版开始，按分钟和卸载时保存。累计页单列「所选合计」和「全部历史」，后者还包括旧版和曾经计量过的其他网卡。
- 选择记录 network-adapters.tsv 和统计记录 network-usage.tsv 位于 %LOCALAPPDATA%\Island\state。只保存标识、名称、时间和流量，不保存 IP。不会补记关闭插件或未选择该卡时的流量。

## 验证

按[开发指南](../../docs/guide/index.md)准备同级的 `island` 宿主仓库。在插件仓库根目录运行以下命令。如果没有启动 Island，将 `$dll` 直接设为安装目录中的 `lua51.dll` 路径。

```powershell
$dll = Join-Path (Split-Path (Get-Process -Name island | Select-Object -First 1).Path) 'lua51.dll'
python -B -m qa.run_lua $dll plugins/network/tests/test.lua
python -B -m qa.run_lua $dll plugins/network/tests/usage.lua
python -B plugins/network/tests/choice.py $dll
python -B -m qa.run_lua $dll plugins/network/tests/live.lua
```

前三组使用模拟数据或隔离目录，最后一组只读 Windows 网卡。宿主联测在 `qa/host` 中运行 `cargo test --locked --test plugin_network`，详见[验证说明](../../CONTRIBUTING.md#验证)。
