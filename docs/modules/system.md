# 系统订阅与采样

## 订阅变化

`island.devices`、`island.power` 和 [island.media](media.md) 都提供 `watch(event?)`。默认事件名为模块名。成功返回可 `:cancel()` 的订阅，失败返回 `nil, err`。

```lua
local devices = require "island.devices"
island.on("island.devices", function()
  for _, device in ipairs(devices.poll()) do
    island.log.info(device.action, device.name)
  end
end)
local watch = assert(devices.watch())
island.on("unload", function() watch:cancel() end)
```

**`island.devices`**：随包文件 `island/devices.dll`。`list()` 返回设备数组或 `nil, err`。初始枚举不投递连接事件。之后的连接和断开事件入队时唤醒，`poll()` 一次取走当前队列，空队列返回空数组。每项含设备字段及 `action`（`connected` 或 `disconnected`）。

`list(true)` 开启后台采集，立即返回当前快照（首次可能为空）。先监听 `island.devices.battery`，收到事件后调用 `list()` 读取缓存，不需要调用 `poll()`。短时间内的刷新请求会合并；`watch()` 失败或尚无快照时，后台也会补查设备列表。未开启后台采集的宿主调用者仍可用 `list()` 同步枚举。独立 LuaJIT 没有宿主事件队列，`list()` 会限时等待采集结果。

「显示与设备」在启动、连接状态变化、手动刷新及按设置间隔（默认 30 秒，可关闭自动刷新）请求采集。刷新期间保留上次的电量和充电状态，收到回执后再一起更新面板、偏好页和低电量提醒。八爪鱼 6 查询失败、推送设备明确关机或读数过期时清除相应电量。

`battery` 为 0–100 的整数，未知时为 `nil`；已知充电状态时附带布尔字段 `charging`，由档位或电压曲线估算时附带 `approximate = true`，分体耳机（如 AirPods、ROG Cetra、Sony PULSE Explore）附带 `parts = { left?, right?, case? }`（每项含 `battery` 与可选 `charging`）。设备 `kind` 含 `headphones`、`speaker`、`microphone`、`phone`、`camera`、`bluetooth`、`mouse`、`keyboard`、`gamepad`、`wireless`。

「显示与设备」在胶囊、展开卡片和连接提示中使用双耳塞图标表示真无线耳机。优先根据分体读数判断，只有总电量时按 FreeClip、AirPods 等常见名称识别。头戴式耳机和无法判断的普通耳机仍使用原图标。电量卡片和偏好页按图标类型标注「真无线耳机」或「头戴式耳机」，卡片顶栏只显示设备数量。展开后，左侧图标外的电量环显示设备总电量，总电量未知时只显示图标。分体耳机右侧按左耳（L）、右耳（R）、充电盒分三列显示电量，各列按自身电量显示预警和告警颜色。闪电标在正在充电的部件旁，仅有整机充电状态时标在设备类型旁。缺少读数时显示灰色 `--`，设备明确上报的 `0%` 仍按零电量显示。收起时沿用耳机总电量，偏好页保留分体文字明细。

连接发现与电量采集覆盖蓝牙、音频端点、Xbox 无线适配器、USB 接收器和部分有线设备。0.5.5 的 USB 接收器目录有 773 组 VID/PID。多个型号可能共用一组编号，同一型号也可能有多个接口。识别出接收器后，仍需外设在线、接口和回复符合协议才能显示电量。

本版对照 [MyFinder 设备电量读取器 v2.0.9](https://github.com/wushuai0802/myfinder-device-battery/tree/43ea590cacabd3f365cf6c39f88ce43cf407ed07) 的 134 个读取器、2 个原生配置和 64 份内置方案核对协议，在 Rust 模块内实现。新增路径以公开协议、回包样本和离线测试验证，未逐台实测。固件差异、厂商软件独占、描述符不完整或无法区分同名设备时可能没有读数。

- **蓝牙与分体耳机**：优先合并 Windows PnP 节点属性 `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2` 与 AEP 属性；支持 BLE GATT 电池服务（BAS 1.1 `0x180F`：`0x2A19` 电量与 `0x2BED` 充电状态）以及已配对 AirPods 的 Apple `0x004C` 连续互通被动广播（左耳、右耳、充电盒独立电量与充电标记）。
- **Beats 和黑鲨耳机**：支持 14 个 Beats 型号标识，已确认身份的 Apple 耳机缺失部件读数最多沿用 60 秒。JoyBuds Plus 需匹配接收器、产品名和音频端点，连续收到同一近距离来源的广播后才显示。附近有其他同型号耳机时仍可能误匹配。
- **手机连接**：只读 Microsoft Phone Link 在本地生成的 `StartMenuCompanion.json`，仅取已连接状态、电量和充电信息，不上传文件。支持中、英、日文卡片，文件超过 2 MiB 或距更新已满 30 分钟时跳过。无法可靠关联同一手机的蓝牙条目时，可能同时出现两项。
- **蓝牙键鼠和手柄**：仅补充 Windows 已连接且容器匹配的设备。罗技 `046D:Bxxx` 通过 HID++ 2.0 查询；DualSense、DualShock 4、Joy-Con、Switch Pro 和部分八位堂手柄只监听已有报告。手柄只发送简化帧时保留系统读数，不主动切换模式。
- **华为真无线耳机**：对已连接且名称匹配的经典蓝牙耳机（如 HUAWEI FreeClip 2、FreeClip、FreeArc、FreeBuds Pro 2 等）通过标准串口服务短暂查询电量。按设备报告的顺序展示左耳、右耳、充电盒和各自的充电状态，不推断实际佩戴方向。总电量优先用耳机报告值，缺失时采用有读数的耳机中较低的电量。盒电量不参与耳机低电量提醒。仅返回总电量或通道被其他程序占用时可回退到系统读数。FreeBuds 5i 不启用此查询。
  - 随设备刷新复用后台线程，同一连接每分钟最多查询一次，单次最多等待 3 秒并受整轮预算限制。失败后至少间隔 2 分钟重试，连续失败 3 次后暂停到重新连接。采集时不再复用 3 分钟前的分体数据，观察到断开时清除。若控制通道打开后 10 秒内检测到断开，本次插件加载期间不再探测该耳机。手动刷新也遵循以上限制。
  - 协议参考 [BrimDeck 的华为耳机解析](https://github.com/MoFeng2223/BrimDeck/blob/5b2deaef870b5387518df7e44d2f7468b61e68f5/src/BrimDeck.Core/Buds/HuaweiBuds.cs) 和 [EZBuds 的 FreeClip 2 协议记录](https://github.com/CenSher/EZBuds/blob/main/PROTOCOL.md)。在已连接 FreeClip 2 的 Windows 电脑上可运行 `cargo test -p island-devices live_freeclip_2 -- --ignored --nocapture` 核对实机读数。
- **AirPods Pro**：支持一代、二代（Lightning、USB-C）和三代，广播电量按 10% 一档显示。优先按配对身份匹配。Windows 只配对经典蓝牙且没有电量读数时，若仅连接一副经系统确认型号的 AirPods Pro，尝试用同型号、近期唯一且连续收到的近距离广播估算。附近有多副同型号耳机时可能无法读取或误匹配。
- **ATK N9 V2 大师版（Ultimate）耳机**：通过 2.4G 接收器（`373B:1262`）或 USB 数据线直连（`373B:1261`）读取电量百分比和充电状态。一个接收器与一个直连口同时接入时，保留接收器的设备设置，优先显示直连读数。蓝牙模式依赖 Windows 上报电量。
- **Xbox 无线适配器**：识别 `045E:02E6/02FE` 并通过 `Windows.Gaming.Input` / `XInput` 映射实际在线的无线手柄及分段近似电量。仅在本轮没有已识别手柄时补充匿名无线 XInput 槽位，混接时可能少显示手柄。
- **飞智八爪鱼 6 系列**：`37D7:2502` 支持 2.4G 接收器和 USB 直连。只对唯一的 `FFA0:0001` 厂商接口发送 `GET_INFO`。无编号报告的负载为 32 字节，Windows 输入、输出缓冲区各为 33 字节。电量每档约 10%；仅有充电状态时不显示百分比。休眠、无响应、档位未知或校验失败不会产生新的百分比。仅识别到游戏控制器接口时无法读取。
  - 协议依据：[Linux HID 补丁](https://lkml.iu.edu/2612.1/14208.html)与 [Apex 6 Pro 固件 9.0.6.8 的接收器及有线回包](https://github.com/mkaliaha/openflydigi/blob/db102f67af42e3d48bc4510a63571a4e1d8e2855/tests/fixtures/apex6-hardware.json)。插件端用上述回包做离线测试，仍需 Windows 实机确认。
- **其他飞智手柄**：黑武士 4/5 Pro（`37D7:2401`）、冰原狼 4（`37D7:2414/2601`）和八爪鱼 5（`37D7:2501`）每档约 20%。黑武士 3 Pro、黑武士 4 Pro、八爪鱼 4 和冰原狼 1–3 代还可用 2.4G 接收器的 DInput 模式（`04B4:2412`），按回包区分型号。部分 XInput 固件隐藏厂商接口，无法读取电量。
- **CompX 键盘接收器**（`3554:FA09`）：从同一接收器中选择唯一支持双向 20 字节 `0x13` 报告的通信接口。迈从 BY 型号查询无响应时，旧固件仍可通过 `FF02:0002` 确认键盘在线并读取电量。支持标准 HID 电池用途的设备也可使用系统读数。部分键盘的厂商报告 `06/8` 恒报满电，插件不使用该报告。
- **VGN V98 Pro V2 键盘**：2.4G 接收器（`320F:5088`）可读电量百分比，USB 数据线直连（`320F:5055`）还能区分充电中与已充满。单个接收器和单个同型号有线口同时连接时，优先显示直连读数。蓝牙模式（`VGN V98pro BT1/BT2/BT3`）依赖 Windows 上报电量。
- **VGN N75 V2 及同协议键盘**：N75 V2 的 2.4G 接收器（`391D:2A01`）读取电量百分比，USB 直连（`391D:2003/2004`）还读取充电状态。蓝牙模式（`VGN N75 V2 BT1/BT2/BT3`）显示 Windows 上报的电量。
  - 同样支持 V108（接收器 `391D:2A02`，直连 `391D:2005/2006`）、V87 V2（`258A:027B`，直连 `258A:026A`）和 V98 Pro V3（`258A:024F/027F`，直连 `258A:024E/027E`）。仅 V108 和 `258A:024F` 接收器显示已核实的充电状态。
  - 一个接收器与一个匹配的直连口同时连接时，保留接收器的设备设置，优先显示直连读数。多个同型号设备无法一一对应时分别显示。
- **RK100 键盘**：查看电量建议使用蓝牙（如 `RK100-5.0`），显示 Windows 上报的百分比。可识别 RK100 RGB Wireless（`258A:004B`）；常见的 `25A7:FA70` 接收器与多款键盘共用，只有通用产品名时显示为键盘接收器，目前没有可靠的 2.4G 电量读数。
- **前行者 X98 键盘**：支持 1K（`258A:0233`、`0C45:FEFA`）和 8K（`258A:02D7`、`372E:106C`）接收器读取电量。按产品名和 HID 接口选择协议，`0C45:FEFA` 还需核对设备信息。蓝牙模式依赖 Windows 上报电量。
- **前行者 Z108 三模键盘**：按 `Fn + 1/2/3` 选择蓝牙通道，在 Windows 中连接 `Z108`，显示系统上报的电量。`Fn + 4` 是 2.4G 模式，暂未核实其专用电量协议。
- **高斯 GANSS GS3104T PRO 键盘**：通过 2.4G 接收器（`05AC:024F`）读取电量百分比和充电状态。该 ID 与有线键盘等设备共用，查询前核对无线产品名和 HID 接口。蓝牙模式依赖 Windows 上报电量。
- **盖世小鸡 GameSir 手柄**：超新星（Super Nova / T4NPro）推荐使用 PC 模式的 2.4G 接收器（`3537:103E`）。将背部开关拨到 2.4G，长按 `X + Home`，第 2、4 盏灯闪烁时松开，常亮即连接成功。接收器与九尾狐（Tarantula Pro）共用型号 ID，按 SAPJoy 设备信息区分。USB 直连（`3537:100E`）仅在固件提供同一厂商接口时可读；蓝牙模式依赖 Windows 上报电量。
  - 启明星 2、Nova Vision、T3XS、风行者 2（Cyclone 2）、Cyclone 3、N3S 和 G7 Pro 8K 按型号读取 HID 厂商报告。普通 G7 Pro 的 Xbox 模式接收器（`3537:105E/106B/109C/10BB`）只使用能唯一匹配的 `Windows.Gaming.Input` 电量。
  - 超新星等手柄充电时可能只报告状态（`charging = true`、`battery = nil`）。此时面板显示充电图标和“充电中”，不显示上次的百分比，也不触发低电量提醒。
- **2.4G 物理接收器热插拔与多协议引擎**：按 `cfgmgr32` 根 `USB\VID_XXXX&PID_XXXX\<实例>` 归并复合 HID 集合，并监听 `GUID_DEVINTERFACE_USB_DEVICE` 热插拔事件，同口重插按 `DEVPKEY_Device_LastArrivalDate` 立即刷新。内置纯 Rust 厂商协议覆盖：
  - 多槽接收器：罗技 HID++ 2.0 / 1.0（Unifying、Bolt、Lightspeed、Centurion、G435/G325、Astro，多设备展开为 `usb:...#<slot>`）、雷蛇 OpenRazer、华硕 ROG（Omni 多槽位键鼠、SpeedNova 耳机、Raikiri 手柄）、海盗船 Slipstream Bragi 等。
  - 耳机、键鼠和手柄：HyperX、赛睿、CompX、ATK / VGN / VXE、迈从、雷柏、达尔优、狼蛛、黑爵、前行者、漫步者/HECATE、飞智、盖世小鸡、北通、八位堂、雷神、机械师、小米、NuPhy、水月雨、怒喵、外星人、卓威、Pulsar、Lamzu、WLmouse、Finalmouse、Keychron、JBL、Jabra、Audeze、索尼 INZONE、乌龟海岸、Steam 手柄接收器等。部分设备也可通过标准 HID 电池用途（`0x06/0x20`、`0x0D/0x3B`、`0x85/0x64..0x66`）读取。
  - 非 HID 专用传输：索尼 INZONE H9 和初代 ATK N9 Pro / Ultra 限定同一 USB 父设备的串口；大疆 DJI Mic / Mic Mini / Mic Mini 2 使用 `2CA3:4011` `MI_06` WinUSB 只读 DUML 流，支持 TX1/TX2 双发射器。
  - 雷蛇 Barracuda X `1532:0550` 和 Audeze Maxwell Xbox 直连候选 `3329:4B1E` 仅被动接收已有的完整电量回复，未收到时无读数。部分雷蛇耳机固件依赖远程模式，部分 ATK `373B:1278` 固件可能依赖额外握手。西伯利亚 T7/K06S 会过滤疑似固定的满电值，可能漏掉真实满电。

厂商查询按协议核对 VID/PID、接口号、用途页、用途、报告 ID 和长度，共用编号还需核对产品名或其它接口。被动上报机型只读打开；部分键盘检测到按键按下会跳过查询，以免吞键。每轮共用 6 秒可取消采集预算；一般 USB 设备休眠无回复时保留上次读数，至少 5 秒后才重试。

**`island.power`**：随包文件 `island/power.dll`。收到事件后调用 `status()` 读取电池是否存在、供电、充电与节电状态。系统报告电量时提供 `percent`（0–100），能估算剩余放电时间时提供 `remaining_seconds`（正整数秒）。失败返回 `nil, err`。

## 单次定位

`require "island.location"` 加载 `island/location.dll`，加载本身不访问位置。只在用户使用定位功能时调用 `request()`，返回请求 `req` 或 `nil, err`。模块检查 Windows 现有权限，只在已允许时读取一个点，不订阅位置变化。仅接受卫星、Wi-Fi 和蜂窝网络来源；坐标在返回 Lua 前四舍五入到 0.1°。

- 用 `island.every` 每 250 ms 调用一次 `req:poll()`。取点由 WinRT 限时 15 秒，延迟轮询仍可读取已完成的结果。未完成时无返回值；成功返回含 `latitude` 和 `longitude` 的表，失败返回 `nil, err`。
- `err` 为 `denied`（未授权）、`unavailable`（超时或不可用）或 `closed`（请求已结束）。拿到结果即停表。放弃、关闭偏好或卸载时停表并调用 `req:cancel()`，可重复取消。

用法见[天气](../examples/weather.md)。预览只用样例，不能在加载、预览或构建视图时申请定位。

## 资源采样

「资源占用」仅在活动可见时每秒采样。隐藏或关闭全部读数时取消计时器并释放采样器。重新显示后重新建立差分基线，需要两次采样的读数在预热时显示为「—」。

`island.resources` 对应 `island/resources.dll`。`open(options?)` 创建独立采样器，`cpu`、`gpu`、`memory`、`disk` 默认全开。

- 约每秒调用一次 `:sample(details?)`。预热、关闭或不可用的计数器省略对应字段。`:close()` 释放查询，可重复调用。
- `uptime` 为含休眠的开机秒数，`boot_time` 为估算的 Unix 开机时间。占用率 0–1，频率 MHz，功率 W，容量字节，吞吐量字节/秒。
- GPU 取最忙引擎，磁盘取物理盘平均活动时间，吞吐量按性能时钟计时。GPU 或磁盘直读首次失败或连续两次读取失败时，单独切换到 PDH 并重新预热。若添加计数器失败，每 10 次采样重试缺项。CPU 功率只累计 RAPL Package，硬件功率计取最高单表读数。
- 可选 `defer_details = true` 将频率、功率和显存用量推迟到 `:sample(true)` 采集，首次展开需预热。收起后保留占用率和磁盘吞吐的差分基线。默认 `false`。

仅在展开时传 `true` 采集明细，传 `false` 或省略参数会释放明细查询，保留总览的采样基线。以下数组仅在相应资源已开启且有数据时返回：

- `cores`：按逻辑处理器组号和编号排序。每项含 `id`（如 `"0,3"`），可选 `usage`、`mhz`。实际频率不可用时可返回 `requested_mhz`（系统请求频率）。
- `cpu_top`、`memory_top`：各取前三个进程实例，含 `name` 和整机 CPU 时间占比 `usage` 或私有工作集字节数 `bytes`。同名进程不合并。CPU 差分需两次有效采样。

## 主接口与外网查询

`island.network` 对应 `island/network.dll`。`sample()` 只查本机路由。无可用路由返回 `nil`，否则返回主接口 `id`、`name`、本地 `ip`、单调秒数 `at`、累计字节 `sent` / `received` 和可选下行链路速率 `link`（bit/s）。切网用 `id` 和 `ip` 一起判断，计数可能重置。

`lookup(event)` 异步查询 Cloudflare，4 秒内读取至多 4 KiB HTTPS 响应。启动成功返回 `true`，失败返回 `nil, err`。事件载荷为 `外网 IP\n国家或地区`，查询失败为空串。

新请求替换旧请求。`lookup(nil)` 取消并回收线程。先取消旧事件订阅，避免接收已入队的旧结果。

### 滚动流量

「网络速度」在隐藏时仍每秒计量，以识别切网和计数器重置。隐藏时不逐秒发布视图，精简态只在连接状态改变时刷新，紧凑态按显示的数值和单位判重，展开后逐秒更新趋势图。

自动模式使用 `network.sample()` 的主出口。手动模式用 Windows IP Helper 读取所选接口的独立计数，逐卡差分后将合计增量交给 `network.traffic`。单卡断开时该卡的增量为零。所有模式沿用一份全局流量历史。另按接口标识记录逐卡收发量与最近 1440 分钟的增量，自动模式归到本次主出口，手动模式归到对应的已选接口。切换选择仅重置采样基线和短时趋势。

`network.traffic(tx, rx, flush?)` 接受本次上传、下载的**增量字节**（非负整数）。同一接口和地址的连续样本才做差分。首次、重连、计数回退和离线时传 `0, 0`，正常卸载时调用 `network.traffic(0, 0, true)` 补写。

返回 `since`（累计起始 Unix 秒）、`sent` / `received`（跨重启累计）、`day_sent` / `day_received`（含当前分钟的最近 1440 分钟）及 `hours`（从早到晚 24 项，每项含 60 分钟的 `sent` / `received`）。时间窗口按本机时钟移动，停机时段不补算。

同一 Windows 用户共享 `%LOCALAPPDATA%\Island\state\network-traffic.bin`，仅记录版本、时间、时钟回拨序号和收发计数。有增量时跨分钟原子保存。时钟回拨时清除未来分钟的记录，保留累计值。`persistent = false` 表示最近一次读写失败，仍在内存中累计并重试。异常退出或卸载时仍无法写入，可能丢失尚未保存的增量。

[随包模块](index.md) · [资源和网速示例](../examples/plugins.md)
