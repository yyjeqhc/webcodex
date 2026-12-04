# 续接状态与控制者检查点

[English](continuation-status.md)

Goal Plan 和 Runtime Console 将**续接条件**与 Host 派发、新回合证明分开展示。
就绪表示现有 operator 声明与当前精确、已授权的载体满足就绪检查，不保证立即启动新回合：
聊天应用仍可能延迟或要求用户确认。未就绪不禁止普通手动继续。
`accepted` 只是 Host 确认派发；只有精确 Wake consume 才证明本次续接回合运行。
本改动不新增就绪字段、权限或调度器。

控制者必须等齐选定工作者时，使用已有 Goal-scoped `AgentWait(mode=all)`：
显式关联确切 Task，并在启动执行**之前**注册 Wait。部分终态保留独立事实，
不产生逐 Task 控制者 Wake；最后一个匹配才创建一个 Wait Wake。执行 Wake 保持独立。
`delivery_unknown` 应核对原派发，不得盲目再次发送。

## 消息级载体

Agent continuation v33 将 View 视为可替换的消息级载体，而非永久在线的会话 Host。
离开视口本身不撤销权限；重新进入视口、页面恢复运行时立即核对精确状态。
浏览器冻结与 BFCache 暂停分别限制新派发。卸载只解除确切 View 的绑定，
持久化 Wake 仍由 Server 持有。

Goal 原子 Handoff 成功后停止使用前任 Attempt，并复用当前 Host Window 中已挂载的
Agent Continuation 卡片。**同一张卡片轮询并处理后续所有 Wake。**
不得在每轮 Wake、恢复回合、Task handoff 或 Goal checkpoint 后再次调用
`present_agent_continuation`。仅首次设置，或确认当前 Host Window 已无存活 View
（例如 iframe 确实卸载/重开，或经授权替换 Endpoint）时，才展示一次新卡片。
确实需要重新展示时使用当前 `agent_continuation_ref`；旧版 Server 未返回此字段时，
先通过 `list_agent_identities(agent_id)` 读取确切控制者。显式 null 不改变已提交的 Handoff。
旧 View 收到权威 `view_superseded` 成功观察后永久停止轮询，不解绑新载体，也不续租旧载体。
不得仅为刷新 View 而轮换 Endpoint；缺少当前引用、不能展示或绑定被拒绝均是阻塞，
而非恢复证明。派发结果未知时不得自动重发。

真实验收：连续消费 30 次精确 Wake，全程只使用最初的同一张卡片，**新增卡片数必须为零**。
重复测试滚出/滚回视口、后台 Tab、冻结/恢复与 iframe 卸载/重挂载；只有确认 View 丢失时
才允许一次明确重新展示。记录 View 生命周期、generation、准确的 Wake 消费及无重复业务执行证据。
无头测试夹具或绑定成功不能证明 ChatGPT 实际渲染或无人值守调度。

## ChatGPT 验收

在显式配置的测试控制者上展示 continuation card，并结束设置回合。下一回合展示确切
Goal Plan，检查就绪文案没有承诺零点击执行。触发一次已授权测试更新，分别检查 Host
派发与新回合证明。若 Host 要求 Send，由用户明确确认，再检查恢复回合消费原 Wake。
对于 ALL 检查点，先完成两个选定工作者之一；两者都结束前不应产生控制者 follow-up。
不要使用生产任务。

本地 DOM/React 测试验证文案与 accepted/consume 分离，Store 测试验证 ALL attention
抑制；这些结果不证明真实 Host 调度或确认弹窗次数。
