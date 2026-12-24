# 米家（开发版）

在「米家 → 家庭与设备」用中国大陆区米家 App 扫码，在手机上确认。选择家庭后，按房间或名称搜索并勾选最多 8 台设备。只有一个家庭时自动进入。更换家庭会清空常用设备。

需要 Island 0.4.13 或以上。进入「展开外观」调整宽度（380–640 DIP）与高度（240–360 DIP），默认 460 × 260。展开后滚轮、上下拖动或 PageUp / PageDown 切换常用设备。展开时读数超过 30 秒会重新读取；手动刷新还会重新获取家庭、设备和在线状态。速率和读数是最近一次采样值。超时后请刷新确认设备实际状态。

| 设备 | 按型号提供的功能 |
| --- | --- |
| 路由器 | 只读。网络状态、上传和下载速率、已连接设备数、Wi-Fi 7。未知速率单位显示 `—`，不推断为零 |
| 水暖毯、电热毯 | 电源、目标温度、当前温度、水位；支持部分型号的左右、上下、脚背分区和独立电源 |
| 灯、单路插座 | 电源；灯可调亮度和色温 |
| 空调、风扇、新风机、空气净化器、加湿器、除湿机、取暖器、温控器 | 电源、风速、目标温度或目标湿度，按规格显示环境读数 |
| 温湿度计、空气监测仪、门窗和人体传感器 | 温湿度、PM2.5、CO₂、开合或人体状态、电量 |
| 窗帘、扫地机器人、洗衣机 | 只读。窗帘开合度、机器运行状态、电量 |

控件由公开规格和成功回读的属性决定，同类设备功能可能不同。共享只读、离线、拆分通道、组合或无法唯一匹配的设备不提供控制。电源开启后才可调节；水暖毯若声明远程控制锁，开机和调温前会再次读取许可。无法确认许可时仅允许关机。私有协议的组合温区值不作拆分。

## 原生接口

`require "island.mijia"`。先监听 `island.mijia.ready`，再用 `mi.start()` 取得工作线程句柄。`mi.request(worker, op, ...)` 成功返回 `1`，失败返回 `nil, err`。同一句柄一次只受理一个操作。事件只唤醒插件线程；`mi.take(worker)` 未完成时不返回值，完成后返回一次结果或 `nil, err`。等待期间每秒补查，避免唤醒事件丢失。

| op | 参数 | 成功结果 |
| --- | --- | --- |
| `login` | 无 | 登录二维码图片字节，交给 `island.prefs.image` |
| `poll` | 无 | 等待本次扫码确认，返回仅供存入本插件凭据槽的会话字节 |
| `homes` | 首次传会话字节，刷新时省略 | 清空设备绑定，返回家庭选项 `[{value,label}]` |
| `devices` | 家庭 ID | 切换至目录内的家庭，返回 `[{id,name,room,online,readonly}]` |
| `read` | 设备 ID 的 JSON 数组 | 按设备 ID 返回能力和已核实的读数 |
| `write` | 设备 ID、下列可写字段名、JSON 布尔值或数字字符串 | 执行一次，回读确认后只返回目标设备 |

后四项用 `island.json.decode` 解码。设备卡片含 `supported`，可选 `locked`。属性含 `value`、`writable`，可附 `range = [最小值, 最大值, 步长]`、枚举 `label` 和 `choices = [{value,label}]`。缺值表示未取得有效读数。

- 电源：`power`、`leftPower`、`rightPower`。调节：`brightness`、`colorTemperature`、`targetTemperature`、`targetHumidity`、`speed`。分区：`leftTemperature`、`rightTemperature`、`upperTemperature`、`lowerTemperature`、`footTemperature`、`backTemperature`。
- 只读：`temperature`、`humidity`、`pm25`、`co2`、`battery`、`water`、`position`、`contact`、`occupied`、`state`、`remote`。`contact=true` 表示门窗闭合。
- `router` 为上游只读报告，含可选的 `network`、`upload` / `download`（`{value,unit}`）、`connectedDeviceCount`、`wifi7`。

写入只使用最近一次读取时绑定的服务、属性和权限，不能由界面传入物理地址。`unconfirmed` 表示两次回读均未证实目标，不能自动重发。

扫码确认等待最多 610 秒，受二维码有效期限制；其他请求最多 45 秒。退出、卸载或取消扫码调用 `mi.close(worker)`，不能撤销已经发出的操作。登录过程关窗会取消扫码。凭据仅保存在本插件的 Windows 凭据槽，退出登录删除该槽。上游库仍沿用米家桌面版的安装标识、网络偏好和公共规格缓存。插件不使用桌面版的活动账号或云助手授权。

[随包模块](index.md)
