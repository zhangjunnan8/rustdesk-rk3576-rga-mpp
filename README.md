# RustDesk RK3576 RGA/MPP

在 KICKPI K7（Rockchip RK3576）上，将 X11 桌面通过 RustDesk 发送到官方 Windows 客户端。板端使用双缓冲采集桌面，RGA 将 BGRA 转为 NV12 并直接写入 MPP 的输入缓冲区，VPU 负责 H.264 编码。Windows 端沿用官方客户端。

**1080p 全屏运动实测**中，服务端每秒取得 **59.13** 个 H.264 帧，Windows 窗口观测到 **41.91 FPS**。三轮无探针测试中，Windows 实际显示 **40.44–43.52 FPS**。RGA 的主要收益是降低板端 CPU 开销。在近 60 FPS 的全屏输入下，两版客户端平均都约为 42 FPS。

## 在 K7 上安装

[下载 ARM64 安装包和 SHA-256 校验文件](https://github.com/zhangjunnan8/rustdesk-rk3576-rga-mpp/releases/tag/v1.5.3-rk3576.1) · [中文安装教程](res/rkmpp/INSTALL.zh-CN.md)

适用环境为 RK3576、Ubuntu 24.04 ARM64、厂商 MPP/RGA 运行库和 X11 桌面。安装包包含图形界面和硬编码服务。将 `.deb` 与 `SHA256SUMS` 下载到板上的同一目录，在该目录运行：

```sh
sha256sum -c SHA256SUMS && sudo apt install ./rustdesk-rk3576-rga-mpp-1.5.3-r1-arm64.deb
```

安装会重启服务。Windows 控制端沿用官方客户端。教程包含从旧部署升级、直连设置、确认 RGA/MPP 生效和回退步骤。

## 各阶段提升了多少

测试使用 RK3576、Ubuntu 24.04 arm64、1920×1080 无头 Xfce/X11 桌面、Windows 官方 RustDesk 1.5.3、局域网 Wi-Fi 直连，客户端画质 50、上限 60 FPS。窗口帧率通过画面上的帧编号计数。延迟从板端开始绘制，到 Windows 观察到对应画面。P50 是中位数，P95 是 95% 的样本都能达到的延迟上界。

### 1. 修正无头桌面刷新，接入原生 MPP

第一组在 1080p 桌面中央运行 1280×720 运动动画。原始无头环境中，Xfwm 自动垂直同步造成约一秒的画面滞后。

| 被控端 | Windows 显示 FPS | 延迟 P50 | 延迟 P95 |
| --- | ---: | ---: | ---: |
| 官方 VP9，Xfwm 自动垂直同步 | 1.00 | 1016 ms | 1237 ms |
| 官方 VP9，无头桌面关闭垂直同步 | 9.16 | 156 ms | 182 ms |
| 原生 MPP H.264，两轮 | 30.71–30.97 | 86–88 ms | 116–117 ms |

在相同的无头刷新设置下，原生 MPP 把显示帧率从约 9 提到 31 FPS。此时每帧仍要依次取图、比较并保存画面、用 libyuv 转色、把 NV12 复制到 MPP 缓冲区，再等待码流。

### 2. 双线程流水线，采集与编码重叠

独立 X11 线程把下一帧读入另一个共享内存槽。视频线程可以同时处理上一帧，每次最多预取一帧。两版在同一天、同一窗口运动场景各测两轮。

| 处理方式 | Windows 显示 FPS | 延迟 P50 | 延迟 P95 |
| --- | ---: | ---: | ---: |
| 串行 MPP | 31.50–31.60 | 82–83 ms | 114–116 ms |
| 双缓冲多线程 MPP，CPU 转色 | 46.44–48.46 | 81–83 ms | 100–116 ms |

平均显示帧率从 **31.55 升到 47.45 FPS（+50.4%）**，中位延迟基本持平。独立跟踪中，841 次编码里有 837 次与下一帧取图重叠。

### 3. RGA 直接写入 MPP

CPU 转色版将 NV12 先写入临时缓冲区，再做一次整帧复制。RGA 版复用导入的 X11 采集槽，直接写入编码器的 NV12 DMA 缓冲区，等待 RGA 写完后提交编码。以下是这一阶段当天重测的对照。

| 运动场景（远程桌面均为 1080p） | 处理方式 | Windows 显示 FPS | 延迟 P50 | 延迟 P95 |
| --- | --- | ---: | ---: | ---: |
| 1280×720 窗口动画 | CPU 转色，两轮 | 38.32–40.17 | 87 ms 左右 | 133–146 ms |
| 同一窗口动画 | RGA，两轮 | 41.72–43.54 | 76–80 ms | 91–114 ms |
| 全屏 1920×1080 动画 | CPU 转色，两轮 | 41.99–42.00 | 77–79 ms | 92–95 ms |
| 同一全屏动画 | RGA，三轮 | 40.44–43.52 | 74–77 ms | 92–116 ms |

全屏输入实际为 59.72–59.87 FPS。RGA 三轮共覆盖 84 个完整秒，每秒显示 34–48 个不同画面。带探针的一轮里，单独测得 X11 取图 9.42 ms、RGA 转色 4.42 ms、MPP 从绑定输入到取得包数据 7.86 ms，采集与视频线程同时工作。现有测量还不能把服务端编码输出和 Windows 窗口帧率的差额分摊到传输、解码、呈现和采样。

单独在 K7 上交替运行两种输入方式，固定相同的 1080p 测试画面、4146 kbps 码率和 H.264 编码器。每种方式 4 轮，剔除预热后各统计 400 帧。

| 每帧平均 | CPU 转色及复制 | RGA 直写 |
| --- | ---: | ---: |
| 转色耗时 | 6.12 ms | 4.41 ms |
| 转色期间调用线程使用的 CPU 时间 | 6.07 ms | 1.90 ms |
| 从开始转色到取得 H.264 码流 | 16.58 ms | 12.15 ms |
| 上述全过程的进程 CPU 时间 | 9.62 ms | 2.85 ms |

在这组独立测试中，取得码流的耗时降低约 **27%**，进程 CPU 时间降低约 **70%**。窗口动画、全屏动画和独立编码测试采用不同负载，性能比较应使用同一组内的对照。[逐轮数据和测量口径](res/rkmpp/validation-k7.md)

## 从源码构建与手动部署

已验证环境为 K7 的 Ubuntu 24.04 arm64、厂商 MPP/RGA 驱动及开发包、X11 桌面。先安装匹配的官方 RustDesk 1.5.3 ARM64 桌面包及构建依赖，确认服务账号可使用 `/dev/mpp_service` 和 `/dev/rga`。[工具链、依赖及构建说明](res/rkmpp/README.md)

```sh
git submodule update --init --recursive
bash res/rkmpp/build.sh
python3 res/rkmpp/test-encoder.py --rga
```

构建产物为 `target/release/liblibrustdesk.so`。测试部署使用 systemd 只读挂载，将定制库仅提供给 RustDesk 服务。以下命令在 K7 上运行，假设已安装官方 1.5.3 包，重启会中断当前 RustDesk 会话。

```sh
sudo install -D -m 0644 target/release/liblibrustdesk.so /opt/rustdesk-rk3576/librustdesk.so
sudo install -d /etc/systemd/system/rustdesk.service.d
printf '%s\n' '[Service]' 'BindReadOnlyPaths=/opt/rustdesk-rk3576/librustdesk.so:/usr/share/rustdesk/lib/librustdesk.so' |
  sudo tee /etc/systemd/system/rustdesk.service.d/30-rk3576.conf >/dev/null
sudo systemctl daemon-reload
sudo systemctl restart rustdesk
```

在被控端的安全设置中启用“直接 IP 访问”，设置自己的固定密码。客户端连接 `<可路由的 K7 地址>:21118`。本项目的实测部署允许任意可达 IPv4/IPv6 来源进入 `21118/TCP`，关闭了 LAN 发现，并以 RustDesk 作为 K7 的远程桌面。公网可达性还取决于上游路由和防火墙。会话日志出现 `RGA BGRA to shared MPP NV12 input active` 可确认走到了 RGA 直写路径。

## 源码与许可

这是基于上游 [RustDesk 1.5.3](https://github.com/rustdesk/rustdesk/tree/95cca3f661f635b3cc85c04935fe8d96d8f432ef) 的源码快照。`libs/hbb_common` 固定在 `fae47e024dd83cef6aaecde0aa7d11731df11649`。K7 相关代码集中在 `libs/scrap/src/common/rkmpp.{c,rs}`、`libs/scrap/src/x11/` 及 `src/server/video_service*`。构建和验证工具位于 `res/rkmpp/`。上游版权声明和 AGPL-3.0 许可随源码保留。[上游 README](README.upstream.md) · [许可证](LICENCE)
