# 在 KICKPI K7 安装 RustDesk RGA/MPP 版

适用于 KICKPI K7（RK3576）、Ubuntu 24.04 ARM64、厂商内核和 X11 桌面。安装包内含 RustDesk 1.5.3 官方 Flutter 桌面程序和定制服务端编码库。一台板只需安装一个 `.deb`。Windows 控制端可以继续使用官方 RustDesk 1.5.3。

## 1. 检查板端环境

在板上运行以下命令。架构应为 `arm64`，MPP 和 RGA 设备应存在，APT 应能找到两个厂商运行库。此次验证使用 `librockchip-mpp1 1.5.0-1` 和 `librga2 2.2.0-1`。缺少设备或运行库时，请先使用与板卡匹配的厂商内核、镜像及软件源。安装二进制包只需要运行库。

```sh
dpkg --print-architecture
. /etc/os-release && echo "$PRETTY_NAME"
ls -l /dev/mpp_service /dev/rga
apt-cache policy librockchip-mpp1 librga2
```

首次部署请先准备一个已登录的 X11 桌面。在桌面终端运行 `echo "$XDG_SESSION_TYPE"` 应显示 `x11`。K7 的实测使用 Xfce。没有桌面会话的纯命令行系统需要先配置显示会话。

## 2. 下载、校验、安装

在板端 SSH 或本地终端运行。新装和从官方 1.5.3 升级使用同一条安装命令。安装会启动或重启 RustDesk 服务，正在使用的 RustDesk 会话可能断开。

```sh
mkdir -p ~/Downloads/rustdesk-rk3576 && cd ~/Downloads/rustdesk-rk3576
base=https://github.com/zhangjunnan8/rustdesk-rk3576-rga-mpp/releases/download/v1.5.3-rk3576.1
deb=rustdesk-rk3576-rga-mpp-1.5.3-r1-arm64.deb
curl -fLO "$base/$deb" && curl -fLO "$base/SHA256SUMS" &&
  sha256sum -c SHA256SUMS && sudo apt install "./$deb"
```

也可从[发布页](https://github.com/zhangjunnan8/rustdesk-rk3576-rga-mpp/releases/tag/v1.5.3-rk3576.1)手动下载同目录中的两个文件。若 APT 报依赖无候选，请检查上一步的发行版和软件源。软件包名是 `rustdesk`，版本为 `1.5.3+rk3576.1`。已有配置保存在原位置，包不预置密码或防火墙规则。

**从手动挂载编码库的旧部署迁移**。先用 `systemctl cat rustdesk` 检查现有设置。在 `/etc/systemd/system/rustdesk.service.d/` 中，旧版 `30-k7-mpp.conf` 或 `30-rk3576.conf` 可能仍将 `/opt/` 下的编码库挂载到 `/usr/share/rustdesk/lib/librustdesk.so`。仅对包含这条旧挂载的文件操作。把只有旧挂载的配置备份到该目录之外；如果同一文件还有其他设置，只删除旧挂载那一行。保留直连、安全和网络配置。如果自定义了完整的 `/etc/systemd/system/rustdesk.service`，升级前另存备份，官方 1.5.3 的卸载脚本在升级时可能清理该文件。完成迁移后运行：

```sh
sudo systemctl daemon-reload
sudo systemctl restart rustdesk
```

## 3. 设置直连并验证编码

1. 在被控端 RustDesk 的「设置 → 安全」中启用「直接 IP 访问」，设置自己的固定密码。首次连接使用板端可路由的 IP 和端口，例如在客户端输入 `<板端IP>:21118`。
2. 使用 UFW 的主机可以运行 `sudo ufw allow 21118/tcp`，这条规则允许所有可达来源。使用 nftables 或其他防火墙时，在现有策略中放行对应 TCP 端口。若要求仅直连，还需延续原有的发现和中继限制；包不会代改这些策略。
3. 从 Windows 官方客户端连接，选择 H.264（若有此选项），让远端画面持续运动数秒。检查服务和实际使用的库：

```sh
dpkg-query -W rustdesk
systemctl is-active rustdesk
systemctl cat rustdesk
sudo ss -ltnp 'sport = :21118'
pid=$(systemctl show -p MainPID --value rustdesk)
sudo nsenter -t "$pid" -m -- sha256sum /usr/share/rustdesk/lib/librustdesk.so
sha256sum /usr/lib/rustdesk-rk3576/librustdesk.so
```

两个 SHA-256 应相同。本次发布的编码库是 `481a66ae49aa08a2531b72af0108f1b3b3bae8fb4ff740f2f27c4f99971f0d2b`。看到相同哈希表示服务能加载正确的库，实际走到硬件路径要看会话日志：

```sh
sudo journalctl -u rustdesk -b --no-pager | grep -F 'RGA BGRA to shared MPP NV12 input active'
sudo grep -rF 'RGA BGRA to shared MPP NV12 input active' \
  /root/.local/share/logs/RustDesk /home/*/.local/share/logs/RustDesk 2>/dev/null | tail -5
```

出现此消息说明这一会话已用 RGA 把 BGRA 转成 NV12 并写入 MPP 输入缓冲区，再交给 VPU 编码。若一直没有该消息，先排查会话是否使用 H.264、X11 是否有持续更新的画面、设备节点是否可访问，以及自定义 systemd 挂载是否覆盖了包内设置。无头 Xfce 下若画面滞后且所有显示输出都已断开，可在该 X11 桌面的用户终端执行 `bash /usr/lib/rustdesk-rk3576/headless-vblank.sh`。该脚本调整 Xfwm 垂直同步，会替换当前会话的窗口管理器。

## 4. 卸载或退回官方版

只卸载软件使用 `sudo apt remove rustdesk`，之后无法再通过 RustDesk 连接。需要退回官方 1.5.3 时，在 SSH 或本地终端运行：

```sh
curl -fLO https://github.com/rustdesk/rustdesk/releases/download/1.5.3/rustdesk-1.5.3-aarch64.deb &&
  echo 'fa85e8d3ccd45e2e303c2d1359af5dc51aa93d880e39ba47c9b04bfabd82ae19  rustdesk-1.5.3-aarch64.deb' | sha256sum -c - &&
  sudo apt install --allow-downgrades ./rustdesk-1.5.3-aarch64.deb
```

确认 `dpkg-query -W rustdesk` 显示 `1.5.3`。如有旧的手动编码库挂载，请按上文迁移步骤清理，随后检查服务及直连设置。

## 从源码制作同类安装包

在配有开发依赖的 Ubuntu 24.04 ARM64 板端依照[源码构建说明](README.md)编译。额外需要 `dpkg-dev` 和 `binutils`。把上游 ARM64 安装包下载到当前目录，然后运行：

```sh
objcopy --strip-unneeded target/release/liblibrustdesk.so /tmp/rustdesk-rk3576-core.so
bash res/rkmpp/package-deb.sh ./rustdesk-1.5.3-aarch64.deb /tmp/rustdesk-rk3576-core.so ./target/deb
```

打包脚本验证上游安装包的 SHA-256、定制库架构、RGA 日志标记及两版 Flutter 桥导出符号，使用 `dpkg-shlibdeps` 生成依赖，并在输出目录写入安装包和 `SHA256SUMS`。
