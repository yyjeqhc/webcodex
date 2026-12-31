# WebCodex Desktop 使用指南

[English](desktop-guide.md) | [简体中文](desktop-guide.zh-CN.md)

Desktop 负责启动和维护本机 WebCodex Runtime；用户只需要在 ChatGPT 等 AI 客户端中描述要做的工作。本机使用不需要在 Desktop 里先选择、添加、激活或取消注册 Project。首次安装、Tunnel 配置和系统权限请看[安装与连接指南](desktop-install.zh-CN.md)。

贡献者如果要做 frontend/Tauri 开发、从源码加载 runtime、构建 NSIS/DMG 或运行原生安装 smoke，请看 [Desktop 开发与打包](DESKTOP_DEVELOPMENT.zh-CN.md)。

全新安装后点击**开始使用**。Desktop 在当前用户下准备本机服务，观察到两个服务就绪后打开连接页。稍后可在**项目**中添加文件夹。其他角色、自定义程序和服务控制位于**设置 → Runtime 与服务**。 [Windows 实机验收清单](desktop-windows-acceptance.zh-CN.md)

## Runtime 项目清单

**项目**页显示当前 Runner 已观察到的 Runtime Project，包括 Git 分支、活跃 Session 和最近活动。**添加本机文件夹**是显式授权并注册本机其他目录的可选入口，不是模型开始工作的前置步骤。Runtime Project identity 仍然承担授权、路由、持久化、审计和 Session 边界，但它不是用户需要在 Desktop 中维护的前置资源。

本机 Full Runtime 中，ChatGPT / 模型调用直接提供具体工作目录。`work_on_project(path)` 会复用已经注册的精确 Project；如果尚未注册且 Runner policy 允许，则按需自动注册。多个 Project 可以并发存在，打开一个不会撤销另一个。

Runner 文件系统 policy 仍然是权限边界。全新 Desktop 的本机 Runner 使用 Runner 的正常默认策略；`allowed_roots` 为空时，其有效范围默认是当前用户的 home 目录。显式 Runner policy 可以进一步收窄范围。这个范围是 Runner 级授权，与 Runtime Project identity 分开：例如 E 盘中的 Project 不会因此获得 F 盘访问权，只有 F 盘目标路径也落在 `allowed_roots` 内时，Runtime 才能在那里解析或注册 Project。Project 注册本身不会扩大这个权限范围。

## 配置与数据

打开**设置 → 配置与数据**，查看当前 Environment root、Desktop 实际 app-data root，以及保存的 Server、Runner、Tunnel、凭据、数据和日志位置。各领域仍保留原有权威存储。页面投影保存的配置，不确认正在运行进程的有效位置；未知、缺失、远程和尚未配置分别显示。只有 Native 确认的本机目录提供打开入口。journal 或系统日志显示已有查看方式，Desktop 活动和进程输出明确标为内存内容。

刷新、复制路径和 JSON 导出都由用户明确触发。导出包含私有本机路径和身份元数据，请选择自己控制的私有目录，并在分享前检查。默认**备份清单**说明安全投影、排除内容及恢复缺项，不包含配置、凭据、数据库、日志或项目文件，不能恢复环境。不完整的路径清单禁止导出。完整秘密备份和恢复需另行设计。详见[格式与实际验证报告](implementation/configuration-inventory-backup-manifest.md)。

如果历史运行状态快照占用大量空间，可在此复制本机 Server 数据库路径，按[离线清理状态审计摘要](CLI.zh-CN.md#离线清理状态审计摘要)操作。即使已关闭 Desktop，也需确认 Server 已停止。

## Runner 任务容量

**项目 → 设备** 显示每个 Runner 上报的持久任务运行数、排队数和当前生效的并发上限。计数来自 Server 的容量聚合；已请求停止的任务在真正终止前仍计入运行数，因为它们仍占用执行槽位。离线、过期、不可用或未上报的状态不会显示为零使用量；普通请求调度队列单独计算。

打开 **设置 → Runtime 与服务 → Runner 任务容量**，可为 Desktop 管理的本地 Runner 保存 **1–64** 的整数并发上限。未配置时默认值为 **32**，已有显式配置值保持不变，已保存的配置与实际生效值分别显示。**保存并热应用** 暂存身份匹配的本地 Runner 配置，保留其他内容，随后使用 Check → Reload 与 Generation Fence 验证生效。明确拒绝时只回滚未被外部修改的候选；结果不确定时要求核对，不盲目重试或回滚。运行中的 Job 继续执行。

**重启 Runner…** 保留为独立操作，仍需确认中断警告。重启会应用已保存的 Runner 配置，可能中断任务、浏览器会话和用户接管。Desktop 复用现有进程所有权或持久服务重启机制。远程及独立管理的 Runner 保持只读，需由实际管理者修改并应用配置。只有刷新后的 Runner 状态上报新上限，界面才会确认它已生效。

## Windows 启动与升级

**登录后启动（推荐）**使用用户会话内的 Task Scheduler 计划任务，是普通 Desktop 的默认路径，不需要管理员账户或服务密码。Server、Runner 和 Tunnel 使用已登录用户的身份。关闭 Desktop 不会停止这些任务；退出 Windows 登录后，用户会话路径结束。

**计算机启动时（高级）**收在**高级部署选项**中，使用 SCM，面向需要登录前在线的长期运行或远程托管机器。它需要管理员授权，文件权限和桌面会话权限也与普通桌面进程不同；它不是普通启动方式的“更稳定、更强大版本”。

旧 Desktop 自管环境升级时保留原有 Server、Runner 身份、项目及已保存的 Tunnel 凭据。新的迁移默认使用用户会话启动；中断的迁移和已经托管的环境沿用记录中的管理方式，不会悄悄把现有 SCM 服务换成第二套计划任务。应修复诊断所指问题后继续原操作，不要删除配置或重新创建连接。

## 第一次使用

1. 在新电脑上打开 Desktop，点击**开始使用**，即可在当前登录用户下准备一套本机 Server 与 Runner，无需选择初始项目。其他部署角色和服务控制仍可在设置中查看。
2. 配置完成后可以选择**连接 AI 应用**、**项目**或**打开概览**。连接应用后，就可以在其中描述工作。请求给出工作目录后，Runtime 会在 Runner 允许的范围内自动解析或注册对应 Project。后续打开 Desktop 只观察已保存的持久服务，不会自动重启被主动停止的组件。
3. **项目**页显示已经出现的 Runtime Project。需要手动添加本机目录时，点击**添加本机文件夹**，选择目录后确认**授权并添加文件夹**。这会显式允许现有本机 Runner 访问该目录及其子目录，并复用原有 Server 与 Tunnel 凭据；不需要新的 Tunnel ID 或 API Key。仅查看的 viewer 连接不提供本机目录添加入口。
4. 只有需要让 ChatGPT 从外部访问本机时，才配置 **OpenAI Secure Tunnel**。Tunnel 负责连接，不定义 Project 权限。
5. 观察到真实项目调用只能证明此前发生过客户端使用，不能证明宿主此刻在线。

选择**连接其他电脑**时，填写从本机可访问的中心 Server 直接地址，并通过受保护输入提供一次性配对码。ChatGPT 使用另一条 OpenAI Tunnel 连接；Tunnel 地址和主节点的环回地址不能作为追加 Runner 的接入口。无需主节点的 Tunnel Key 或 bootstrap 凭据。已有连接复用原身份。**高级**保留明确的 Server-only、viewer-only 设置；重新打开设置不会改变既有环境的角色或服务所有权。

如果只想临时共享一个项目，打开**返回全部配置方式 → 高级**，选择 **用 Quick Share 共享项目** 和连接提供方。Quick Share 仍保留显式项目选择和独立的临时生命周期。

## 添加其他设备

在已保存的本地 Server 环境中，打开**项目 → 添加设备**；没有设备清单时也可使用。打开窗口不会签发配对码。填写其他机器可访问的 Server 地址，再明确点击**创建邀请**。邀请权限由现有 Core 和 Server 检查决定；填写的地址仅用于接入说明，不选择签发目标。窗口不会修改监听地址、防火墙或服务设置。

配对码默认掩码显示，有效期十分钟，仅可使用一次。**查看配对码**和每项复制操作都需要明确点击。在追加机器安装 WebCodex，选择**连接其他电脑**并输入地址与配对码，初始项目可以跳过。关闭窗口、切换环境或本地展示期结束后清除所展示的配对码；关闭不会撤销 Server 上的邀请。失败或结果未确认时不会自动生成新码。

点击**查看设备和项目**刷新现有授权清单。邀请已创建、Runner 在线、ChatGPT 真实读取项目是不同的观察结果。项目文件保留在各自机器上；同名、同路径项目仍按 Runner 与项目身份区分。

## 每天从首页开始

首页显示 ChatGPT 和 Gemini 的连接状态，以及项目和服务事件入口。「最近活动」列出本次概览中会话更新最晚的三个项目。点击「需要处理」，可筛选已加载的会话，查看未完成的待办、问题、风险或失败的检查。没有默认项目也可以启动桌面版。

- **项目**：展示已观察到的 Runtime Project，并提供可选的**添加本机文件夹**入口。模型 / Runtime 的路径解析仍是正常工作方式。
- **活动** 与 **扩展**：围绕所选 Session 或已观察上下文关联的 Runtime Project 工作。
- **连接**：独立管理外部可达性，不改变 Project 权限。
- **设置**：提供 Runner 配置、诊断和显式运维控制。

持久环境使用[统一安装指南](unified-installation.zh-CN.md)中的共享配置和服务生命周期。Desktop 还显示 Server 授权的机器与项目清单；远程路径在此电脑仅作展示，不会作为本机目录使用。viewer 没有本机 Runner。[原生平台验收记录](unified-deployment-validation.md)明确区分自动检查与真实安装、迁移验收。

项目页先展示工作目录，再展示**执行任务的设备**。Runner 是在这些设备上读取文件和执行命令的服务；“已连接 Server”表示该服务在线。**暂时无法接入桌面**仅说明截图、窗口及鼠标键盘操作所用的桌面会话不可用，文件与命令操作不依赖此状态。未上报或过期的桌面状态会单独标明，不会被当成不可用；桌面会话已连接也不代表系统权限已经授予。本机的检查按钮打开设置中的文件访问与权限，不会启动服务或自动申请权限。

活动页分为**工具调用**、**工作会话**和**服务事件**。工具调用按来源展示最近一次调用，点击可查看完整记录；“调用完成”只描述工具执行结果，不确认 ChatGPT 已收到响应。工作会话展示进度、正在执行的任务和待确认事项；“未结束”不表示正在运行。检查结果使用明确的状态，重复任务计数与空的关注项不再占据列表，HTTP 传输与内部标识保留在详情中。

点击项目名称可查看该项目的工作会话，点击路径旁的「复制路径」可复制本机或远程设备上的项目路径。项目表显示本次概览中未结束的会话数。「暂不可用」表示缺少统计数据。非 macOS 平台的桌面访问设置会解释权限检查不可用，并提示检查桌面登录与项目页的会话状态；不会把缺少权限观测当作桌面工具不可用。

ChatGPT 在不同工作目录之间切换时，不需要先停止 Runtime 或 OpenAI Secure Tunnel。Runtime 会根据当前 Runner policy 解析兼容路径，并按需注册 Project。
## 连接 ChatGPT

打开**连接 → 连接 ChatGPT**，填写 OpenAI Tunnel ID 和 API key 后点击**保存**。专用表单已选定连接提供方与本机 Server 归属；可选名称及自动启动放在**高级**中。高级**添加连接**编辑器仍保留自定义设置。若保存后提示**重启 Server**，明确点击该操作应用配置，再等待连接就绪。保存凭据不代表 Tunnel 或 ChatGPT 已连通。

在 ChatGPT 中使用同一个 Tunnel ID 添加或连接 WebCodex，认证方式选择无。API key 保留在桌面版中。具体网页创建步骤见[安装指南](desktop-install.zh-CN.md)。**使用 ChatGPT** 会请 ChatGPT 使用本机 Runner 的确切 `client_id` 调用 `get_runtime_status`。调用后返回指南，即可看到 Server 上次成功处理匹配检查的时间，无需选择默认项目。如果有默认项目，指南还会请 ChatGPT 读取文件，并单独显示项目活动。

默认的 Full 本机部署会显示“本机 Server 上次成功处理的 ChatGPT Runtime 检查”。常规 OpenAI Tunnel 使用受保护的 Server bootstrap 凭据转发请求。Desktop 核对已保存的本机环回 Server 绑定，以及你当前对目标 Runner 的访问权限。这个时间适用于该 Server 上的各个 Tunnel，不标记具体用户或 Tunnel 配置。通过个人凭据或受管用户 OAuth 发起的检查单独标记为“通过此账户”。指南显示两个授权范围内较新的一次。升级旧版 Tunnel 或 Server 后，请重新执行一次只读检查，以记录所需的来源和目标。[按账户授权的连接方式](MCP.zh-CN.md#oauth2)

## 连接 Gemini 网页版

打开**连接 → 连接 Gemini**。ChatGPT（OpenAI Secure Tunnel）与 Gemini（Cloudflare + OAuth）可以同时连接到同一个本机 WebCodex Server，互不冲突。如果检测到本机已有 WebCodex，点击**检查并继续**。Desktop 会先核对进程归属、项目清单、原有配置和运行中的作业，再记录迁移。阅读服务切换的影响后，再点击**确认保存并切换服务**。中断的迁移沿用原恢复记录；若上次失败的迁移未留下已安装的后台服务，可选择**清理未完成记录并重新检查**。新电脑选择**准备这台电脑 → 开始使用**。两种流程完成后都会回到 Gemini。如果本机连接的是远程 Server，请在运行该 Server 的电脑上配置 Gemini，或向管理员索取 MCP 地址。

1. 点击**连接 Gemini**。Desktop 复用选定的 Cloudflare 连接，或创建 Quick 连接，启用应用注册并启动。首次交互式启动可下载固定版本的组件并校验 SHA-256。等待卡片显示已验证的地址。旧版 Server 首次加载专用入口时可能需要明确确认一次重启。
2. 只有卡片显示 **Gemini MCP 地址（复制完整网址）** 后，才点击 **复制 MCP 地址** 和 **打开 Gemini**。Quick 地址形如 `https://实际随机域名.trycloudflare.com/mcp`，Named 地址形如 `https://你的固定域名/mcp`。**不要在 Gemini 填写 `http://127.0.0.1:端口` 本机转发目标，也不能直接填写另一台 Server 的首页地址。**在 Gemini 网页的 **Settings → Connected Apps → Custom apps** 中添加地址并点击 **Next**。部分界面将 Connected Apps 放在 Personal Intelligence 下。浏览器跳转到 WebCodex 后，核对地址，在 Desktop 展开 **查看连接步骤**，点击 **复制 WebCodex 登录凭据**并确认剪贴板操作，仅把凭据粘贴到该 WebCodex 登录页。这是连接所有者的用户凭据；查看请求的权限后再授权。Gemini 的表单只需 MCP 地址。
3. 在 Gemini 对话中输入 `@` 并选择刚添加的应用，试着说“查看 WebCodex Runtime 状态”。Desktop 会分别显示已观察到的 OAuth 使用和本次连接中成功的 MCP 工具调用。之后直接在对话中使用工具；Gemini 可能要求确认写入操作。[Google 的自定义应用指南](https://support.google.com/gemini/answer/17209137)

新建连接默认可请求[普通工具权限](DEPLOYMENT.zh-CN.md#动态客户端注册)，包括浏览器、屏幕与剪贴板控制、本地 MCP、SSH、Coding Agent 和插件调用。仅向可信应用授权。允许 `mcp:local` 后，可通过 `mcp_tool` 的 `list` 操作查看 Runner 已配置的服务。升级不会扩大旧连接权限。请撤销旧动态客户端，在 Gemini 中移除后重新添加应用并确认授权。若旧凭据提示 `invalid_scope`，请缩小请求范围或让管理员为同一所有者签发权限足够的新 PAT，再登录 WebCodex。

**长期连接**可选择 **使用固定地址**。已有 Named 连接时可直接复用其凭据。首次配置按以下顺序操作。

1. 在 WebCodex 填写 Cloudflare Tunnel ID、计划使用的固定 HTTPS 地址和 Tunnel 令牌，选择随 Server 运行或独立服务及自动启动，然后保存。此时可以先留空 Cloudflare 的路由。
2. 在编辑器或保存后的连接卡片上点击 **复制 Service URL**。在 Cloudflare 将固定主机名指向复制的本机 HTTP 地址，保存路由。如果本机地址暂不可用，请刷新并检查本机服务设置。
3. 在 WebCodex 连接或重新连接。公网验证通过后，将卡片上的 HTTPS MCP 地址复制到 Gemini。已连接时可在 **高级连接设置** 中查看本机 Service URL。

一个 Server 只允许一个活动的 Cloudflare 连接。切换时先停止正在使用的连接，并在编辑配置时明确选择哪个随服务启动。

使用 Cloudflare Named 时，**隧道传输协议**默认设为**自动**，由 cloudflared 选择。UDP 不稳定时可以尝试 **HTTP/2**，需要固定使用 QUIC 时选择 **QUIC**。修改在隧道下次启动时生效。Quick 始终使用 HTTP/2。

| 遇到的情况 | 如何继续 |
| --- | --- |
| 所有者或 Runner 不可用 | 打开 Runtime 设置，检查本机 Server 和同一用户的 Runner。若提示缺少 `cloudflared`，点击**连接 Gemini**可自动下载校验版本，离线环境也可手动安装 2025.4.0 或更高版本后再启动连接。 |
| 暂时无法读取 Gemini 登录所需的信息 | 保持连接运行，WebCodex 会自动重新检查公网登录元数据。 |
| 地址尚未出现或固定地址无法连接 | 等待启动及公网验证完成。Named 请核对 Cloudflare 主机名路由和本机转发目标，修正后重新连接。复制失败时，可手动选中卡片中的地址复制。 |
| 看不到 Custom apps | 根据 [Google 官方文档](https://support.google.com/gemini/answer/17209137)，Gemini 自定义应用目前要求用户位于美国、年满 18 岁、使用个人 Google 账号及英语，并开启 Gemini 历史记录。有用户反馈，在其他地区、使用非英语界面也能使用此功能。实际可用性请以当前账号显示的功能为准。 |
| 首次登录被取消，或尚未观察到授权 | 在 Gemini 重新打开应用完成授权，再查询一次 Runtime 状态。调试时可使用 Developer Mode 的 Event Log。[Google 调试指南](https://developers.google.com/connected-apps/mcp/dev-mode/usage) |
| 关闭窗口或重新启动 | 持久化服务独立运行。重新打开 Desktop 会读取当前连接状态。Quick 停止重建后请复制新地址，在 Gemini 重新添加并授权。Named 保持同一配置、所有者及固定地址时会保留有效授权。 |

需要暂停访问时，在 Desktop 点击 **停止**。要取消 Google 端的关联，在 Gemini 的 Connected Apps 打开该应用的详情，点击 **Disconnect**。要撤销此连接上所有自动注册客户端的授权，请在 Desktop 编辑连接，关闭 **允许自动注册 OAuth 客户端**，点击**保存**。[Google 的断开连接说明](https://support.google.com/gemini/answer/17209137)

## 连接与故障恢复

连接卡片直接显示观察到的隧道与本地 MCP 可达状态。故障会显示具体原因，并提供代理设置、Runtime 或故障诊断入口。页面显示当前网络路径；故障建议使用失败时的代理证据，不会自动更改网络路径。

通过 **添加连接** 或连接卡片的 **编辑** 按钮设置 Tunnel ID 与只写 API key。普通 Tunnel 运行中或停止后均可编辑。保存后，仅替换本应用正在管理的普通 Tunnel，Server 和 Runner 保持运行；原先停止的 Tunnel 不会因保存而自动启动。API key 留空保留已保存密钥，密钥不会回传到界面。

保存和重新连接是两个结果。替换失败时明确提示 **配置已保存，但 Tunnel 尚未恢复**：应重试连接，无需重复输入已保存密钥。旧进程清理未确认时保留所有权及重试能力，不会虚报已停止。Quick Share 仍是独立的临时连接，新凭据在其下次启动时使用。

指南显示上次匹配的 Runner 检查时间，并单独显示项目中的实际工作活动。两者都只说明过去的使用情况。历史为空或无法读取时，连接保持“未验证”，宿主当前是否在线仍未知。

| 看到的情况 | 下一步 |
| --- | --- |
| 本机 Server 或 Runner 已停止 | Core 管理的持久环境可在诊断页明确启动相应服务；重新打开 Desktop 不会启动被主动停止的持久服务 |
| 请求的工作目录超出 Runner policy | 只为目标工作区调整 Runner 访问范围，然后重新发送自然语言请求 |
| Tunnel ID 或 API key 未检测到 | 在配置区填写并保存 Tunnel ID 和 API key；仅使用环境变量时才需退出重开 |
| 启动失败且没有活动隧道 | 修复配置或网络后再次点击启动 |
| 已有隧道报错 | 点击停止，成功后重新启动；停止失败会保留错误和重试入口 |
| 隧道就绪但剪贴板交接失败 | 在连接页重试“复制 Tunnel ID”，或选中 ID 手动复制，无需重启 |
| 隧道就绪，等待 ChatGPT | 在 ChatGPT 配置 Tunnel，然后直接描述要处理的目标工作目录 |
**设置 → 网络** 管理自动、直连和自定义 HTTP 代理。更改运行中隧道的代理前先停止隧道，保存后再启动。

## 指令、Skills 与原生 Tool Plugins

路径按条目显示，可以选择文件或文件夹，也可以直接输入完整路径。添加、编辑和移除先保存在草稿中，点击**保存**后应用；**取消**恢复当前分类的已保存路径。项目预览中没有可用 Skill 时，可使用上方的**添加 Skill 文件夹**。读取 Runner 设置失败时会显示刷新提示，并保留已有路径草稿。

**扩展**按编程代理、SSH 资源、MCP 工具服务、Skills 和指令分类。无需选择项目即可配置共享的本机 Runner 路径；下方项目选择器仅选择只读的扩展预览，全局指令编辑器独立于项目预览。扩展使用分类导航；指令页和 Skills 页仅显示各自的路径配置。切换分类或项目预览保留草稿，保存一类路径不会应用另一类未保存的修改。全局指令文件和 Skill 根目录各支持最多 16 个绝对路径。保存绑定到读到的精确本机 Runner 配置，拒绝过期编辑，保留其他配置、注释、凭据及已有插件设置。viewer 不能通过此页面配置远程 Runner 的本机文件。

**添加原生 Tool Plugin** 可填写新插件 ID、名称、可执行程序、字符串数组形式的参数，以及可选的绝对工作目录。不会覆盖已有 ID；参数仅写入，提交后清空。凭据请使用配置中的 profile。注册列表不代表实时连接状态；已有插件的编辑、移除及高级字段仍通过页面展示的 Runner 配置文件管理。

保存设置不会启动插件或偷偷重启 Runner。**重启本应用管理的 Runner** 是显式操作，会中断该 Runner 当前工作，但保留 Server 和普通 Tunnel。独立运行的 Runner 必须由其实际管理者重启。

## macOS 权限引导

首次前台启动且 Desktop 权限不全时，会显示权限说明，提供请求辅助功能、请求屏幕录制和稍后继续入口。后台登录启动不会弹出对话框抢占其他应用焦点。系统权限请求必须由按钮触发；拒绝或跳过不影响普通项目操作。授权后可在设置页重新检测。

Desktop 的授权结果不等于独立 Runner 已获授权。持久 Runner 的 GUI 操作由同用户交互会话中的 helper 执行，要求活动且未锁定的会话；GUI 不可用时，项目服务仍可在线。应为 macOS 显示的实际 helper 进程授权，并按系统提示重启。旧前台 Runner 仍使用自身的 Computer backend。未观测到的 Runner 授权状态不会被显示为已授权。原生 GUI helper 与会话行为仍需完成[部署验收清单](unified-deployment-validation.md)中的平台检查。Windows 不显示 macOS 专属权限按钮。

## 活动、设置和后台运行

本机 Server 在启动期间退出时，可展开错误提示中的 **详情**。Desktop 会显示可用的退出码；识别到 HTTP 监听绑定失败时，还会显示监听地址和系统错误码，例如 `127.0.0.1:54611` 和 `os error 10013`。诊断从有大小上限的进程输出中提取，不展示任意原始日志，也不改变端口选择或恢复行为。

**活动** 按最新在前显示操作记录。可搜索内容或来源，也可选择 **只看警告和错误**；筛选不会删除记录。

**设置** 按通用、文件访问与权限、网络、Runtime、故障排查、关于与更新分区。选中分区后直接显示配置，无需展开折叠项；在分区之间切换会保留网络和追踪设置草稿，不会自动保存或重启服务。通用包含语言、外观和登录时启动；文件访问与权限包含 Runner 允许目录和 macOS Computer Use 权限。语言也可以在左下角直接切换。支持简体中文、繁體中文、English、日本語、한국어、Deutsch、Français；选择会保存，重开后恢复，活动时间按所选语言格式显示。系统托盘菜单跟随所选语言，后台启动时也会恢复上次选择；原始后端诊断仍使用英文，系统文件选择器的语言由操作系统决定。

关闭窗口只会把 Desktop 隐藏到菜单栏或系统托盘。在 macOS 上，可在菜单栏菜单中开启 **关闭窗口后隐藏 Dock 图标**，窗口关闭期间 Dock 中不再显示图标。持久的 Server、Runner 和 Tunnel 服务独立于窗口运行，退出 Desktop 后也会继续运行。托盘中的 **退出 WebCodex** 会结束 Desktop 及其直接管理的进程，例如临时 Quick Share、旧版由 Desktop 管理的 Runtime 或普通 Tunnel。Core 管理的本机服务需要使用诊断页的明确控制；仅此电脑拥有的组件才显示对应控制。viewer 没有本机 Runner 控制，只有 Server 的电脑也没有 Runner 控制。Desktop 可以通过 Server 连接观察自定义旧服务，但不会接管其生命周期。首页用于旧版 Desktop Runtime 的停止操作还会更新已保存的启动偏好，不会停止独立服务。

macOS 使用 **⌘ + 1–6**，Windows 使用 **Ctrl + 1–6**，依次切换首页、项目、活动、连接、扩展和设置；**⌘ / Ctrl + 7** 打开运行控制台，**⌘ / Ctrl + ,** 打开设置。按住 ⌘ 或 Ctrl 片刻，侧边栏会显示各页面对应的数字。这些导航快捷键在输入框和语言选择框内同样生效，普通输入及复制、粘贴等文本编辑快捷键不受影响。安装版中按 F5 或 ⌘ / Ctrl + R 不会重新加载窗口，避免丢失未保存的草稿；页面右键菜单仅在选中文字或输入框中出现。可用 Tab 聚焦按钮，用 Enter 激活；设置分区支持上下方向键及 Home / End 切换。

Runtime 和故障排查拥有独立设置分区，常用操作直接显示。主动停止后显示“已停止”，点击“启动”继续。活动页优先显示操作结果，勾选“显示进程详情”查看常规进程事件。Tunnel ID 和密钥在连接页配置；API key 不回显。

### 无默认 Project 的 Runtime

Full Runtime 由 Server、Runner 和 Runner 已观察到的 Project 清单组成。Desktop 默认展示 Project 是可选状态；全新的本机 Desktop 会刻意在没有默认 Project 的情况下启动。持久环境也可以只有 Server，或仅作为 viewer。重新打开 Desktop 只观察持久服务，不会启动已主动停止的组件。
Desktop 重启会恢复已保存的 Server/Runner 身份和 Connections，不会预先注册 Project。只有模型驱动的工作解析了具体目录时，才会出现对应 Runtime Project。在线且完整的 Runner inventory 是这些注册状态的权威来源；Desktop 可以清理过期的展示历史，但正常 Desktop UI 不负责修改 Project 注册状态。

项目目录、Git 文件和 Runner policy 是彼此独立的边界：按需注册 Project 只是为已经获得授权的路径创建或复用 runtime identity，不会扩大 `allowed_roots`。

## 本机 Computer 活动与暂停

Windows 原生托盘显示 Computer 观察和控制活动，并为保存的本机 Runner 提供
**暂停 Computer Control**。暂停控制后仍可观察。恢复、可选边缘提示、快捷键和执行边界
见[本机 Computer Control](agent/computer-local-control.zh-CN.md)。
