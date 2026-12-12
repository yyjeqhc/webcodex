import test from "node:test";
import assert from "node:assert/strict";
import { app, flush, toolResult } from "./app_test_support.mjs";

const bindingId = view => view.calls("bind_agent_continuation")[0].params.arguments.binding_id;
const appCallId = call => call.params.arguments.app_call_id;
const businessArgs = call => {
  const { app_call_id, ...args } = call.params.arguments;
  return args;
};
const assertAppCallId = call => assert.match(appCallId(call), /^wc_app_call_[0-9a-f]{16}_[1-9][0-9]{0,5}$/);
const wake = {
  wake_id: `wc_wake_RERERERERERERERE`, attempt_id: `wc_wake_attempt_VVVVVVVVVVVVVVVV`,
  state: "claimed", revision: 2, dispatch_observation: null,
  wait_id: null, wait_match_count: null, wait_match_sequence: null,
};
const projection = {
  version: 1, agent_id: `wc_dagent_ERERERERERERERER`, endpoint_id: `wc_endpoint_IiIiIiIiIiIiIiIi`,
  controller_generation: 1, display_name: "Reviewer", queued_delivery_count: 1,
  host_binding: { bound: true }, wake: { ...wake, state: "pending", revision: 1 },
  dispatch_observation: null, recovery: null,
};
const input = {
  agent_id: projection.agent_id, endpoint_id: projection.endpoint_id,
  expected_controller_generation: projection.controller_generation,
};
const waitId = `wc_agent_wait_ZmZmZmZmZmZmZmZm`;
const waitTaskA = `wc_agent_task_d3d3d3d3d3d3d3d3`;
const waitTaskB = `wc_agent_task_iIiIiIiIiIiIiIiI`;
const waitingWait = {
  wait_id: waitId, target_agent_id: projection.agent_id, state: "waiting", revision: 1,
  created_at_unix_ms: 1000, updated_at_unix_ms: 1000,
  triggered_at_unix_ms: null, resumed_at_unix_ms: null, cancelled_at_unix_ms: null,
  source_count: 2, match_count: 0, match_sequence: 0,
  sources: [
    { ordinal: 0, kind: "agent_task_terminal", task_id: waitTaskA },
    { ordinal: 1, kind: "agent_task_terminal", task_id: waitTaskB },
  ],
  matches: [],
};
const prepared = (current = wake, automatic_message = "Exact test continuation") => toolResult({
  agent_id: input.agent_id, endpoint_id: input.endpoint_id, controller_generation: input.expected_controller_generation,
  wake_id: current.wake_id, attempt_id: current.attempt_id, dispatch_observation: "dispatch_prepared",
  app_protocol: { automatic_message },
});
const hostMessages = view => view.sent.filter(message => message.method === "ui/message");
const displayRequests = view => view.sent.filter(message => message.method === "ui/request-display-mode");
const initDisplay = async (view, modes, displayMode = "inline") => {
  await view.reply(view.sent[0], { protocolVersion: "2026-01-26",
    hostContext: { availableDisplayModes: modes, displayMode } });
};

test("fullscreen dedicated view is requested first; returning inline never reopens automatically", async () => {
  const view = app("mcp_agent_continuation_app.html");
  assert.equal(JSON.stringify(view.sent[0].params.appCapabilities.availableDisplayModes), '["fullscreen","inline","pip"]');
  await initDisplay(view, ["inline","fullscreen","pip"]);
  assert.equal(displayRequests(view).length, 0);
  assert.equal(view.nodes["display-mode"].textContent, "Open full-screen view");
  view.toolInput(input);
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1, "display mode cannot block binding");
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view).length, 1);
  assert.equal(displayRequests(view)[0].params.mode, "fullscreen");
  await view.reply(displayRequests(view)[0], { mode: "fullscreen" });
  assert.equal(view.nodes["display-mode"].textContent, "Return inline");
  assert.equal(view.document.body.getAttribute("data-display-mode"), "fullscreen");
  view.notification("ui/notifications/host-context-changed", { displayMode: "inline" });
  await flush();
  assert.equal(displayRequests(view).length, 1);
  assert.equal(view.nodes["display-mode"].textContent, "Open full-screen view");
  assert.equal(view.document.body.getAttribute("data-display-mode"), "inline");
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view).length, 2);
  assert.equal(displayRequests(view)[1].params.mode, "fullscreen");
  await view.reply(displayRequests(view)[1], { mode: "fullscreen" });
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view)[2].params.mode, "inline");
  await view.reply(displayRequests(view)[2], { mode: "inline" });
  assert.equal(view.calls("bind_agent_continuation").length, 1);
});

test("fullscreen refusal and unavailable modes preserve the inline Wake path", async () => {
  for (const modes of [undefined, ["inline"], ["inline","pip"]]) {
    const view = app("mcp_agent_continuation_app.html");
    await initDisplay(view, modes);
    if (modes?.includes("pip")) {
      assert.equal(displayRequests(view).length, 0, "PiP must not be requested without a user gesture");
      assert.equal(view.nodes["display-mode"].textContent, "Float window");
      view.nodes["display-mode"].onclick();
      await flush();
      assert.equal(displayRequests(view).length, 1);
      assert.equal(displayRequests(view)[0].params.mode, "pip");
      await view.reject(displayRequests(view)[0], {code:-32601,message:"unsupported"});
      assert.match(view.nodes["display-status"].textContent, /connection unchanged/);
    } else {
      assert.equal(displayRequests(view).length, 0);
      assert.equal(view.nodes["display-mode"].hidden, true);
    }
    view.toolInput(input);
    await flush();
    assert.equal(view.calls("bind_agent_continuation").length, 1);
    await view.reply(view.calls("bind_agent_continuation")[0], toolResult({agent_continuation: projection}));
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({agent_continuation: projection}));
    assert.ok(view.calls("acquire_agent_continuation_wake").length > 0);
  }
});

test("fullscreen is the preferred dedicated view when PiP is unavailable", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await initDisplay(view, ["inline","fullscreen"]);
  assert.equal(displayRequests(view).length, 0);
  assert.equal(view.nodes["display-mode"].textContent, "Open full-screen view");
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view).length, 1);
  assert.equal(displayRequests(view)[0].params.mode, "fullscreen");
  await view.reply(displayRequests(view)[0], {mode:"fullscreen"});
  assert.equal(view.nodes["display-mode"].textContent, "Return inline");
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view)[1].params.mode, "inline");
  await view.reply(displayRequests(view)[1], {mode:"inline"});
  assert.equal(view.nodes["display-mode"].textContent, "Open full-screen view");
});

test("Host may decline fullscreen and grant PiP instead", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await initDisplay(view, ["inline","fullscreen","pip"]);
  view.nodes["display-mode"].onclick();
  await flush();
  assert.equal(displayRequests(view)[0].params.mode, "fullscreen");
  await view.reply(displayRequests(view)[0], {mode:"pip"});
  assert.equal(view.nodes["display-mode"].textContent, "Return inline");
  assert.match(view.nodes["display-status"].textContent, /Fullscreen was not granted.*PiP instead/);
});


// Simulate the strict published Agent continuation projection schema used by a Host:
// undeclared fields are dropped recursively rather than being forwarded to the View.
function projectContinuationByPublishedSchema(value) {
  const projected = {
    version: value.version,
    agent_id: value.agent_id,
    display_name: value.display_name,
    endpoint_id: value.endpoint_id,
    controller_generation: value.controller_generation,
    endpoint_lease_expires_at_unix_ms: value.endpoint_lease_expires_at_unix_ms,
    host_binding: {
      bound: value.host_binding.bound,
      adapter_kind: value.host_binding.adapter_kind,
      production_auto_resume_available: value.host_binding.production_auto_resume_available,
    },
    wake: value.wake === null ? null : {
      wake_id: value.wake.wake_id,
      state: value.wake.state,
      revision: value.wake.revision,
      wait_id: value.wake.wait_id,
      wait_match_count: value.wake.wait_match_count,
      wait_match_sequence: value.wake.wait_match_sequence,
    },
    queued_delivery_count: value.queued_delivery_count,
    dispatch_observation: value.dispatch_observation,
    recovery: value.recovery === null ? null : { kind: value.recovery.kind },
  };
  return projected;
}

async function boundView(options = { deliverToolMeta: false }) {
  const view = app("mcp_agent_continuation_app.html", options);
  await view.initialize();
  view.toolInput(input);
  await flush();
  await view.reply(view.calls("bind_agent_continuation").at(-1), toolResult({ agent_continuation: projection }));
  return view;
}

test("Agent Wait card tracks waiting -> triggered -> resuming -> resumed without a second dispatcher", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({
    ...input,
    events: [
      { kind: "agent_task_terminal", task_id: waitTaskA },
      { kind: "agent_task_terminal", task_id: waitTaskB },
    ],
    idempotency_key: "wait-card",
  });
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  view.toolResult({ agent_wait: { wait_id: waitId, state: "waiting" }, agent_continuation: quiet });
  await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: quiet }));
  assert.notEqual(view.nodes.waitSummary?.hidden, false, "sparse model reference has no revision or target proof");
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: quiet }));
  await view.reply(view.calls("get_agent_wait_state").at(-1), toolResult({ agent_wait: waitingWait }));
  assert.equal(view.nodes.waitSummary.hidden, false);
  assert.equal(view.nodes.waitState.textContent, "Waiting");
  assert.equal(view.nodes.waitMatches.textContent, "0");
  assert.equal(view.nodes.status.textContent, "Waiting for selected event");
  await view.fireTimers(3000);

  const triggeredWake = {
    ...wake,
    state: "pending",
    revision: 2,
    wait_id: waitId,
    wait_match_count: 1,
    wait_match_sequence: 1,
  };
  const triggeredProjection = { ...projection, wake: triggeredWake, queued_delivery_count: 0 };
  await view.reply(
    view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: triggeredProjection }),
  );
  const waitStateCall = view.calls("get_agent_wait_state").at(-1);
  assert.ok(waitStateCall);
  assert.deepEqual(businessArgs(waitStateCall), { wait_id: waitId });
  const triggeredWait = {
    ...waitingWait,
    state: "triggered",
    revision: 2,
    updated_at_unix_ms: 2000,
    triggered_at_unix_ms: 2000,
    match_count: 1,
    match_sequence: 1,
    matches: [{
      sequence: 1, kind: "agent_task_terminal", task_id: waitTaskA,
      task_attempt_id: `wc_agent_task_attempt_mZmZmZmZmZmZmZmZ`,
      terminal_task_state: "succeeded", occurred_at_unix_ms: 2000,
    }],
  };
  await view.reply(waitStateCall, toolResult({ agent_wait: triggeredWait }));
  assert.equal(view.nodes.waitState.textContent, "Triggered");
  assert.equal(view.nodes.waitMatches.textContent, "1");
  assert.equal(view.nodes.status.textContent, "Triggered · resuming…");
  view.toolResult({ agent_wait: { wait_id: waitId, state: "waiting" }, agent_continuation: quiet });
  assert.equal(view.nodes.waitState.textContent, "Triggered", "delayed sparse result cannot regress durable state");

  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.reply(hostMessages(view)[0], {});
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), toolResult({}));

  await view.fireTimers(3000);
  const resumedProjection = { ...quiet, dispatch_observation: "continuation_consumed" };
  await view.reply(
    view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: resumedProjection }),
  );
  const resumedStateCall = view.calls("get_agent_wait_state").at(-1);
  await view.reply(resumedStateCall, toolResult({ agent_wait: {
    ...triggeredWait,
    state: "resumed",
    revision: 3,
    updated_at_unix_ms: 3000,
    resumed_at_unix_ms: 3000,
  } }));
  assert.equal(view.nodes.waitState.textContent, "Resumed");
  assert.equal(view.nodes.status.textContent, "Wait resumed");
  assert.equal(hostMessages(view).length, 1);
});

test("Agent Wait card never filters a competing non-Wait Agent Wake", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ ...input, events: [{ kind: "agent_task_terminal", task_id: waitTaskA }], idempotency_key: "wait-competition" });
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  const oneSourceWait = { ...waitingWait, source_count: 1, sources: waitingWait.sources.slice(0, 1) };
  view.toolResult({ agent_wait: { wait_id: waitId, state: "waiting" }, agent_continuation: quiet });
  await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: quiet }));

  const inboxWake = { ...wake, state: "pending", revision: 1 };
  const competing = { ...projection, wake: inboxWake, queued_delivery_count: 1 };
  await view.reply(
    view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: competing }),
  );
  await view.reply(view.calls("get_agent_wait_state").at(-1), toolResult({ agent_wait: oneSourceWait }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1, "Wait presentation must reuse the global Agent dispatcher for competing Wakes");
});

for (const outcome of ["success", "error", "timeout"]) {
  for (const early of [true, false]) {
    test(`continuation input ${early ? "before" : "after"} initialize ${outcome}, without initial result`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      assert.equal(view.nodes.status.textContent, "Connecting…");
      assert.equal(view.nodes.diagnostics.hidden, true, "technical diagnostics stay hidden in the normal card");
      if (early) view.toolInput(input);
      assert.equal(view.calls("bind_agent_continuation").length, 0);
      await view.initialize(outcome);
      if (outcome === "success" && !early) {
        assert.equal(view.nodes.status.textContent, "Waiting for Agent connection…");
      }
      if (!early) view.toolInput(input);
      await flush();
      assert.equal(view.calls("bind_agent_continuation").length, outcome === "success" ? 1 : 0);
      assert.equal(view.nodes.status.textContent, outcome === "success"
        ? "Connecting…" : "Connection unavailable");
      if (outcome === "success") {
        assert.match(bindingId(view), /^wc_host_binding_[A-Za-z0-9_-]{21}[AQgw]$/);
        assertAppCallId(view.calls("bind_agent_continuation")[0]);
        assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
        const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
        await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: quiet }));
        assert.equal(view.nodes.binding.textContent, "Connected");
        assert.equal(view.nodes.status.textContent, "Ready for queued work");
        await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: quiet }));
        await view.fireTimers(3000);
        assert.equal(view.calls("get_agent_continuation_state").length, 2);
        assertAppCallId(view.calls("get_agent_continuation_state")[1]);
        assert.deepEqual(businessArgs(view.calls("get_agent_continuation_state")[1]), { ...input, binding_id: bindingId(view) });
      }
    });
  }
}

for (const order of [
  ["initialize", "input", "result"], ["input", "initialize", "result"],
  ["result", "initialize", "input"], ["initialize", "result", "input"],
  ["input", "result", "initialize"], ["result", "input", "initialize"],
]) {
  test(`continuation matching bootstrap is idempotent: ${order.join(" -> ")}`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    for (const step of order) {
      if (step === "initialize") await view.initialize();
      else if (step === "input") view.toolInput(input);
      else view.toolResult({ agent_continuation: projection });
    }
    view.toolInput(input);
    view.toolResult({ agent_continuation: projection });
    assert.equal(view.calls("bind_agent_continuation").length, 1);
    await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: projection }));
    const quiet = { ...projection, wake: null, queued_delivery_count: 0, display_name: "Current" };
    await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: quiet }));
    view.toolInput(input);
    view.toolResult({ agent_continuation: projection });
    assert.equal(view.nodes.agent.textContent, "Current");
    assert.equal(view.nodes.wake.textContent, "None");
    assert.equal(view.nodes.binding.textContent, "Connected");
    assert.equal(view.calls("bind_agent_continuation").length, 1);
  });
}

const conflicts = {
  agent_id: `wc_dagent_qqqqqqqqqqqqqqqq`,
  endpoint_id: `wc_endpoint_u7u7u7u7u7u7u7u7`,
  controller_generation: 2,
};
for (const [field, value] of Object.entries(conflicts)) {
  for (const stage of ["initialize", "bind", "state", "acquire", "prepare", "dispatch"]) {
    test(`conflicting ${field} while ${stage} is pending closes the carrier`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      view.toolInput(input);
      let pending = view.sent[0];
      let response = { protocolVersion: "2026-01-26" };
      if (stage !== "initialize") {
        await view.initialize();
        pending = view.calls("bind_agent_continuation")[0];
        response = toolResult({ agent_continuation: projection });
      }
      if (["state", "acquire", "prepare", "dispatch"].includes(stage)) {
        await view.reply(pending, response);
        pending = view.calls("get_agent_continuation_state")[0];
        response = toolResult({ agent_continuation: projection });
      }
      if (["acquire", "prepare", "dispatch"].includes(stage)) {
        await view.reply(pending, response);
        pending = view.calls("acquire_agent_continuation_wake")[0];
        response = toolResult({ wake });
      }
      if (["prepare", "dispatch"].includes(stage)) {
        await view.reply(pending, response);
        pending = view.calls("prepare_agent_continuation_wake")[0];
        response = prepared();
      }
      if (stage === "dispatch") {
        await view.reply(pending, response);
        pending = hostMessages(view)[0];
        response = {};
      }
      view.toolResult({ agent_continuation: { ...projection, [field]: value, display_name: "Foreign" } });
      const count = view.sent.length;
      await view.reply(pending, response);
      view.toolInput(input);
      view.toolResult({ agent_continuation: projection });
      await view.visibility(false);
      await view.fireTimers(3000);
      await view.fireTimers(10000);
      assert.equal(view.sent.length, count);
      assert.equal(view.timers.size, 0);
      assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
      assert.equal(view.nodes.binding.textContent, "Unavailable");
      assert.notEqual(view.nodes.agent?.textContent, "Foreign");
      assert.equal(hostMessages(view).length, stage === "dispatch" ? 1 : 0);
      for (const call of view.sent.filter(message => message.method === "tools/call")) {
        const args = call.params.arguments;
        assert.equal(args.agent_id, input.agent_id);
        assert.equal(args.endpoint_id, input.endpoint_id);
        assert.equal(args.expected_controller_generation, input.expected_controller_generation);
        assertAppCallId(call);
      }
    });
  }
  test(`result-first ${field} conflict in tool input fails before bind`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    view.toolResult({ agent_continuation: projection });
    const key = field === "controller_generation" ? "expected_controller_generation" : field;
    view.toolInput({ ...input, [key]: value });
    await view.initialize();
    assert.equal(view.calls("bind_agent_continuation").length, 0);
    assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
  });
}

for (const bound of [false, true]) {
  for (const order of [
    ["initialize", "input", "result"], ["input", "initialize", "result"],
    ["result", "initialize", "input"], ["initialize", "result", "input"],
    ["input", "result", "initialize"], ["result", "input", "initialize"],
  ]) {
    test(`ref-only bootstrap binds once with initial bound=${bound}: ${order.join(" -> ")}`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      const initial = { ...projection, host_binding: { bound }, wake: null, queued_delivery_count: 0 };
      let resultDelivered = false;
      for (const step of order) {
        if (step === "initialize") await view.initialize();
        else if (step === "input") view.toolInput({ agent_continuation_ref: "~ac1" });
        else {
          resultDelivered = true;
          view.toolResult({ agent_continuation: initial });
        }
        if (!resultDelivered) assert.equal(view.calls("bind_agent_continuation").length, 0);
      }
      await flush();
      assert.equal(view.calls("bind_agent_continuation").length, 1);
      assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
      await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: { ...initial, host_binding: { bound: true } } }));
      view.toolInput({ agent_continuation_ref: "~ac1" });
      view.toolResult({ agent_continuation: initial });
      await flush();
      assert.equal(view.calls("bind_agent_continuation").length, 1);
      assert.equal(view.nodes.binding.textContent, "Connected");
    });
  }
}

for (const ref of ["~ac1", "~ac9999999999999999999"]) {
  test(`ref-only input waits for Server identity: ${ref}`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    await view.initialize();
    view.toolInput({ agent_continuation_ref: ref });
    await flush();
    assert.equal(view.calls("bind_agent_continuation").length, 0);
    assert.equal(view.nodes.status.textContent, "Waiting for Agent connection…");
    view.toolResult({ agent_continuation: projection });
    assert.equal(view.calls("bind_agent_continuation").length, 1);
  });
}

const unavailableInitialResults = [
  ["text-only", { content: [{ type: "text", text: "private-initial-result" }] }],
  ["tool-error", { isError: true, content: [{ type: "text", text: "private-initial-result" }] }],
  ["server-error", { structuredContent: { success: false, error: { message: "private-initial-result" } } }],
  ["missing-projection", toolResult({})],
  ["invalid-projection", toolResult({ agent_continuation: { ...projection, endpoint_id: null } })],
  ["error-with-projection", { ...toolResult({ agent_continuation: projection }), isError: true }],
];

for (const [kind, result] of unavailableInitialResults) {
  for (const order of [
    ["initialize", "input", "result"], ["input", "initialize", "result"],
    ["result", "initialize", "input"], ["initialize", "result", "input"],
    ["input", "result", "initialize"], ["result", "input", "initialize"],
  ]) {
    test(`ref-only final ${kind} closes without binding: ${order.join(" -> ")}`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      for (const step of order) {
        if (step === "initialize") await view.initialize();
        else if (step === "input") view.toolInput({ agent_continuation_ref: "~ac1" });
        else view.notification("ui/notifications/tool-result", result);
      }
      await flush();
      assert.equal(view.nodes.binding.textContent, "Unavailable");
      assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
      assert.doesNotMatch(view.nodes.status.textContent, /private-initial-result|~ac|wc_dagent_|wc_endpoint_/);
      assert.equal(view.sent.filter(message => message.method === "tools/call").length, 0);
      assert.equal(hostMessages(view).length, 0);
      assert.equal(view.timers.size, 0);
      view.toolInput(input);
      view.toolResult({ agent_continuation: projection });
      await view.fireTimers(10000);
      assert.equal(view.calls("bind_agent_continuation").length, 0, "late notifications cannot restart the failed carrier");
    });
  }

  test(`a late valid result cannot replace final ${kind} before ref input`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    view.notification("ui/notifications/tool-result", result);
    view.toolResult({ agent_continuation: projection });
    view.toolInput({ agent_continuation_ref: "~ac1" });
    await view.initialize();
    assert.equal(view.calls("bind_agent_continuation").length, 0);
    assert.equal(view.nodes.binding.textContent, "Unavailable");
  });

  test(`canonical input retains its authorized bind after final ${kind}`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    view.notification("ui/notifications/tool-result", result);
    view.toolInput(input);
    await view.initialize();
    assert.equal(view.calls("bind_agent_continuation").length, 1);
    assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
    await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: projection }));
    assert.equal(view.nodes.binding.textContent, "Connected");
  });

  test(`late final ${kind} does not tear down an established binding`, async () => {
    const view = await boundView();
    view.notification("ui/notifications/tool-result", result);
    await flush();
    assert.equal(view.nodes.binding.textContent, "Connected");
    assert.equal(view.calls("bind_agent_continuation").length, 1);
    assert.equal(view.calls("unbind_agent_continuation").length, 0);
  });
}

test("ref selector allows absent nullable tuple fields without deriving identity", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1", agent_id: null, endpoint_id: null, expected_controller_generation: null });
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  view.toolResult({ agent_continuation: projection });
  assert.equal(view.calls("bind_agent_continuation").length, 1);
});

test("ref selector leaves invocation sidecar to Server without deriving identity", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1", _wc: { ack: [], context: [] } });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  view.toolResult({ agent_continuation: { ...projection, host_binding: { bound: false } } });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
});

test("short presentation reference awaits the authorized exact result before binding", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1" });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(hostMessages(view).length, 0);
  view.toolResult({ agent_continuation: projection });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), {
    ...input, binding_id: bindingId(view),
  });
});

for (const order of [
  ["initialize", "input", "result"], ["input", "initialize", "result"],
  ["result", "initialize", "input"], ["initialize", "result", "input"],
  ["input", "result", "initialize"], ["result", "input", "initialize"],
]) {
  for (let omittedAt = 0; omittedAt <= order.length; omittedAt++) {
    test(`omitted arguments preserves ref bootstrap: ${order.join(" -> ")} at ${omittedAt}`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      for (let index = 0; index <= order.length; index++) {
        if (index === omittedAt) view.notification("ui/notifications/tool-input", {});
        const step = order[index];
        if (step === "initialize") await view.initialize();
        else if (step === "input") view.toolInput({ agent_continuation_ref: "~ac1" });
        else if (step === "result") view.toolResult({ agent_continuation: { ...projection, host_binding: { bound: false } } });
      }
      await flush();
      assert.equal(view.calls("bind_agent_continuation").length, 1);
      assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
      await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: projection }));
      assert.equal(view.nodes.binding.textContent, "Connected");
      assert.equal(view.calls("unbind_agent_continuation").length, 0);
    });
  }
}

test("omitted arguments supplies no selector before or after initialization", async () => {
  const view = app("mcp_agent_continuation_app.html");
  view.notification("ui/notifications/tool-input", {});
  await view.initialize();
  view.notification("ui/notifications/tool-input", {});
  view.toolInput({ agent_continuation_ref: "~ac1" });
  view.notification("ui/notifications/tool-input", {});
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(view.nodes.status.textContent, "Waiting for Agent connection…");
});

test("complete tuple can establish identity after omitted arguments", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.notification("ui/notifications/tool-input", {});
  view.toolInput(input);
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.deepEqual(businessArgs(view.calls("bind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
});

test("omitted arguments preserves an established binding without rebinding", async () => {
  const view = await boundView();
  const status = view.nodes.status.textContent;
  view.notification("ui/notifications/tool-input", {});
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(view.calls("unbind_agent_continuation").length, 0);
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(view.nodes.status.textContent, status);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
});
test("result-first short reference preserves the exact established identity", async () => {
  const view = app("mcp_agent_continuation_app.html");
  view.toolResult({ agent_continuation: projection });
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1", agent_id: null, endpoint_id: null, expected_controller_generation: null });
  view.toolInput({ agent_continuation_ref: "~ac1" });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: projection }));
  assert.notEqual(view.nodes.binding.textContent, "Unavailable");
  assert.equal(view.calls("get_agent_continuation_state").length, 1);
});

test("changed short reference is terminal before a late valid projection", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1" });
  view.toolInput({ agent_continuation_ref: "~ac2" });
  view.toolResult({ agent_continuation: projection });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(view.nodes.binding.textContent, "Unavailable");
  assert.equal(hostMessages(view).length, 0);
});

test("short reference cannot retarget an established identity through a conflicting result", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput({ agent_continuation_ref: "~ac1" });
  view.toolResult({ agent_continuation: projection });
  await flush();
  const pendingBind = view.calls("bind_agent_continuation")[0];
  view.toolResult({ agent_continuation: { ...projection, endpoint_id: "wc_endpoint_AAAAAAAAAAAAAAAA" } });
  await view.reply(pendingBind, toolResult({ agent_continuation: projection }));
  await view.visibility(false);
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(view.calls("get_agent_continuation_state").length, 0);
  assert.equal(view.nodes.binding.textContent, "Unavailable");
  assert.equal(hostMessages(view).length, 0);
});

for (const invalid of [
  null, [], {}, "invalid", 1, true,
  ...["", "~ac1x", {}, "~ac0", "~ac01", "~ac-1", "~ac1\n", "~ac1 ", "~ac" + "1".repeat(20), 1, ["~ac1"]]
    .map(agent_continuation_ref => ({ agent_continuation_ref })),
  { agent_continuation_ref: "~ac1", ...input },
  ...Object.keys(input).map(key => ({ agent_continuation_ref: "~ac1", [key]: input[key] })),
  { ...input, agent_id: input.agent_id.replace("dagent", "agent") },
  { ...input, agent_id: `wc_dagent_${"A".repeat(32)}` },
  { ...input, agent_id: [input.agent_id] },
  { ...input, endpoint_id: `${input.endpoint_id}extra` },
  { ...input, endpoint_id: [input.endpoint_id] },
  ...[0, -1, 1.5, "1", Number.MAX_SAFE_INTEGER + 1, null].map(expected_controller_generation => ({ ...input, expected_controller_generation })),
]) {
  test(`invalid continuation input is terminal: ${JSON.stringify(invalid)}`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    await view.initialize();
    view.toolInput(invalid);
    view.toolResult({ agent_continuation: projection });
    await flush();
    assert.equal(view.calls("bind_agent_continuation").length, 0);
    assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
    assert.equal(view.timers.size, 0);
  });
}

test("continuation accepts only parent complete input with canonical arguments", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input, {});
  view.notification("ui/notifications/tool-input-partial", { arguments: input });
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(view.nodes.status.textContent, "Waiting for Agent connection…");
  view.notification("ui/notifications/tool-input", { arguments: { input } });
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
});

test("nonrecoverable business bind failure stays stopped after a late matching result", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  await view.reply(view.calls("bind_agent_continuation")[0], { structuredContent: { success: false, output: { error_kind: "endpoint_detached" } } });
  view.toolResult({ agent_continuation: projection });
  assert.equal(view.nodes.status.textContent, "Connection unavailable. Queued work is preserved.");
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(view.calls("get_agent_continuation_state").length, 0);
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 0);
});

const replacementOutput = (from = projection) => {
  const successor = {
    ...from, endpoint_id: `wc_endpoint_MzMzMzMzMzMzMzMz`,
    controller_generation: from.controller_generation + 1,
    host_binding: { bound: false },
  };
  return {
    agent_continuation: successor,
    endpoint_recovery: {
      kind: "endpoint_replaced",
      replacement: {
        agent_id: from.agent_id, from_endpoint_id: from.endpoint_id,
        from_controller_generation: from.controller_generation,
        endpoint_id: successor.endpoint_id, controller_generation: successor.controller_generation,
        reason: "endpoint_expired",
      },
      successor_needs_recovery: false,
    },
    replayed: false, state_changed: true,
  };
};

const intermediateReplacementOutput = (from = projection) => {
  const output = replacementOutput(from);
  output.agent_continuation = null;
  output.endpoint_recovery.successor_needs_recovery = true;
  return output;
};

const successorIdentity = (from, output) => ({
  ...from,
  endpoint_id: output.endpoint_recovery.replacement.endpoint_id,
  controller_generation: output.endpoint_recovery.replacement.controller_generation,
  host_binding: { bound: false },
});

test("reopened expired card probes replacement, binds the successor, and dispatches once", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const firstBind = view.calls("bind_agent_continuation")[0];
  await view.reply(firstBind, {
    isError: true,
    structuredContent: { success: false, output: { error_kind: "endpoint_expired" } },
  });
  const recovery = view.calls("recover_agent_continuation_endpoint")[0];
  assert.ok(recovery, "a canonical expiry response must reach the dedicated recovery operation");
  assert.deepEqual(businessArgs(recovery), businessArgs(firstBind));
  const replacement = replacementOutput();
  await view.reply(recovery, toolResult(replacement));
  const nextBind = view.calls("bind_agent_continuation")[1];
  assert.ok(nextBind);
  const current = { ...replacement.agent_continuation, host_binding: { bound: true } };
  assert.deepEqual(businessArgs(nextBind), {
    agent_id: current.agent_id, endpoint_id: current.endpoint_id,
    expected_controller_generation: current.controller_generation, binding_id: bindingId(view),
  });
  await view.reply(nextBind, toolResult({ agent_continuation: current }));
  view.toolInput(input);
  view.toolResult({ agent_continuation: projection });
  await view.reply(firstBind, toolResult({ agent_continuation: projection }));
  assert.equal(view.nodes.binding.textContent, "Connected", "old notifications and replies stay inert");
  const state = view.calls("get_agent_continuation_state").at(-1);
  await view.reply(state, toolResult({ agent_continuation: current }));
  await view.reply(view.calls("acquire_agent_continuation_wake")[0], toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake")[0], toolResult({
    agent_id: current.agent_id, endpoint_id: current.endpoint_id,
    controller_generation: current.controller_generation,
    wake_id: wake.wake_id, attempt_id: wake.attempt_id, dispatch_observation: "dispatch_prepared",
    app_protocol: { automatic_message: "Exact recovered continuation" },
  }));
  assert.equal(hostMessages(view).length, 1);
  await view.reply(hostMessages(view)[0], {});
  await view.reply(view.calls("finish_agent_continuation_wake")[0], toolResult({}));
  await view.fireTimers(3000);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: {
    ...current, dispatch_observation: "dispatch_accepted",
  } }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({
    wake: { ...wake, dispatch_observation: "dispatch_accepted" },
  }));
  assert.equal(hostMessages(view).length, 1);
  await view.teardown();
  assert.equal(view.calls("unbind_agent_continuation")[0].params.arguments.endpoint_id, current.endpoint_id);
});

test("expired successor recovery advances exact one-hop selectors until a live successor", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  let predecessor = projection;
  for (let hop = 0; hop < 2; hop++) {
    const recovery = view.calls("recover_agent_continuation_endpoint")[hop];
    assert.deepEqual(businessArgs(recovery), {
      agent_id: predecessor.agent_id,
      endpoint_id: predecessor.endpoint_id,
      expected_controller_generation: predecessor.controller_generation,
      binding_id: bindingId(view),
    });
    const intermediate = intermediateReplacementOutput(predecessor);
    await view.reply(recovery, toolResult(intermediate));
    predecessor = successorIdentity(predecessor, intermediate);
    assert.equal(view.calls("bind_agent_continuation").length, 1, "expired intermediate successors must not be bootstrapped or bound");
  }
  const finalRecovery = view.calls("recover_agent_continuation_endpoint")[2];
  assert.deepEqual(businessArgs(finalRecovery), {
    agent_id: predecessor.agent_id,
    endpoint_id: predecessor.endpoint_id,
    expected_controller_generation: predecessor.controller_generation,
    binding_id: bindingId(view),
  });
  const final = replacementOutput(predecessor);
  await view.reply(finalRecovery, toolResult(final));
  const successorBind = view.calls("bind_agent_continuation")[1];
  assert.deepEqual(businessArgs(successorBind), {
    agent_id: final.agent_continuation.agent_id,
    endpoint_id: final.agent_continuation.endpoint_id,
    expected_controller_generation: final.agent_continuation.controller_generation,
    binding_id: bindingId(view),
  });
});

test("expired successor recovery stops after eight exact one-hop transitions", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  let predecessor = projection;
  for (let hop = 0; hop < 8; hop++) {
    const recovery = view.calls("recover_agent_continuation_endpoint")[hop];
    assert.ok(recovery, `missing bounded recovery hop ${hop + 1}`);
    assert.equal(recovery.params.arguments.endpoint_id, predecessor.endpoint_id);
    assert.equal(recovery.params.arguments.expected_controller_generation, predecessor.controller_generation);
    const intermediate = intermediateReplacementOutput(predecessor);
    await view.reply(recovery, toolResult(intermediate));
    predecessor = successorIdentity(predecessor, intermediate);
  }
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 8);
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(view.nodes.binding.textContent, "Unavailable");
  assert.equal(view.nodes.status.textContent, "Connection unavailable. Queued work is preserved.");
});

test("expiry replacement retries a lost response with the same selector and accepts one successor", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  const first = view.calls("recover_agent_continuation_endpoint")[0];
  await view.fireTimers(10000);
  const retry = view.calls("recover_agent_continuation_endpoint")[1];
  assert.deepEqual(businessArgs(retry), businessArgs(first));
  const replacement = { ...replacementOutput(), replayed: true, state_changed: false };
  await view.reply(retry, toolResult(replacement));
  await view.reply(first, toolResult(replacement));
  assert.equal(view.calls("bind_agent_continuation").length, 2);
  const current = { ...replacement.agent_continuation, host_binding: { bound: true }, wake: null };
  await view.reply(view.calls("bind_agent_continuation")[1], toolResult({ agent_continuation: current }));
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(view.calls("get_agent_continuation_state").at(-1).params.arguments.endpoint_id, current.endpoint_id);
  assert.equal(hostMessages(view).length, 0);
});

for (const invalid of ["old Endpoint", "old generation", "new generation", "projection mismatch"]) {
  test(`expiry replacement rejects ${invalid} without retargeting or dispatch`, async () => {
    const view = await boundView();
    await view.reject(view.calls("get_agent_continuation_state")[0]);
    const output = replacementOutput();
    const replacement = output.endpoint_recovery.replacement;
    if (invalid === "old Endpoint") replacement.from_endpoint_id = replacement.endpoint_id;
    if (invalid === "old generation") replacement.from_controller_generation++;
    if (invalid === "new generation") replacement.controller_generation++;
    if (invalid === "projection mismatch") output.agent_continuation.endpoint_id = input.endpoint_id;
    for (let index = 0; index < 2; index++) {
      await view.reply(view.calls("recover_agent_continuation_endpoint")[index], toolResult(output));
    }
    view.toolInput(input);
    await view.fireTimers(3000);
    assert.equal(view.calls("recover_agent_continuation_endpoint").length, 2, "malformed recovery retries are bounded");
    assert.equal(view.calls("bind_agent_continuation").length, 1);
    assert.equal(hostMessages(view).length, 0);
    await view.teardown();
    assert.equal(view.calls("unbind_agent_continuation")[0].params.arguments.endpoint_id, input.endpoint_id);
  });
}

test("out-of-viewport carrier immediately reconciles once on reentry without replacing identity", async () => {
  const view = await boundView();
  const initial = view.calls("get_agent_continuation_state")[0];
  await view.intersection(true);
  await view.reply(initial, toolResult({ agent_continuation: { ...projection, wake: null } }));
  await view.intersection(false);
  assert.equal(view.calls("get_agent_continuation_state").length, 1);
  view.advanceTime(90000);
  await view.intersection(true);
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
  const recovered = view.calls("get_agent_continuation_state")[1];
  assert.deepEqual(businessArgs(recovered), businessArgs(initial));
  await view.reply(recovered, toolResult({ agent_continuation: projection }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  await view.intersection(true);
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  await view.teardown();
  await view.intersection(false);
  await view.intersection(true);
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
  assert.equal(hostMessages(view).length, 0);
});

test("browser freeze and resume fence dispatch until both suspension reasons clear", async () => {
  const view = await boundView();
  const initial = view.calls("get_agent_continuation_state")[0];
  await view.lifecycle("freeze");
  await view.lifecycle("pagehide", true);
  await view.reply(initial, toolResult({ agent_continuation: projection }));
  await view.lifecycle("resume");
  assert.equal(view.calls("get_agent_continuation_state").length, 1);
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 0);
  await view.lifecycle("pageshow", true);
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
  await view.reply(view.calls("get_agent_continuation_state")[1], toolResult({ agent_continuation: projection }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  assert.equal(view.calls("unbind_agent_continuation").length, 0);
  await view.teardown();
});

test("freeze during prepare never sends the prepared message after suspension", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake")[0], toolResult({ wake }));
  const preparation = view.calls("prepare_agent_continuation_wake")[0];
  await view.lifecycle("freeze");
  await view.reply(preparation, prepared());
  assert.equal(hostMessages(view).length, 0);
  await view.lifecycle("resume");
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
  await view.reply(view.calls("get_agent_continuation_state")[1], toolResult({ agent_continuation: { ...projection, dispatch_observation: "dispatch_prepared" } }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: { ...wake, dispatch_observation: "dispatch_prepared" } }));
  assert.equal(hostMessages(view).length, 0);
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "delivery_unknown");
  await view.teardown();
});

test("persisted page suspension preserves exact carrier and resumes polling without duplicate dispatch", async () => {
  const view = await boundView();
  const heartbeat = view.calls("get_agent_continuation_state")[0];
  await view.lifecycle("beforeunload");
  assert.equal(view.calls("unbind_agent_continuation").length, 0, "cancelled navigation is not teardown");
  await view.lifecycle("pagehide", true);
  await view.reply(heartbeat, toolResult({ agent_continuation: projection }));
  await view.fireTimers(15000);
  assert.equal(view.calls("unbind_agent_continuation").length, 0);
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 0);
  await view.lifecycle("pageshow", true);
  const resumed = view.calls("get_agent_continuation_state")[1];
  assert.ok(resumed);
  assert.deepEqual(businessArgs(resumed), businessArgs(heartbeat));
  await view.reply(resumed, toolResult({ agent_continuation: { ...projection, wake: null } }));
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(hostMessages(view).length, 0);
  await view.lifecycle("pagehide");
  assert.equal(view.calls("unbind_agent_continuation").length, 1);
});

test("live expiry probe re-arms after cooldown even without an intervening healthy heartbeat", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  await view.reply(view.calls("recover_agent_continuation_endpoint")[0], toolResult({
    agent_continuation: projection,
    endpoint_recovery: { kind: "controller_live", replacement: null, successor_needs_recovery: false },
  }));
  await view.fireTimers(3000);
  await view.reject(view.calls("get_agent_continuation_state").at(-1));
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 1);
  view.advanceTime(30000);
  await view.fireTimers(3000);
  await view.reject(view.calls("get_agent_continuation_state").at(-1));
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 2);
  await view.reply(view.calls("recover_agent_continuation_endpoint")[1], toolResult(replacementOutput()));
  assert.equal(view.calls("bind_agent_continuation").length, 2);
  assert.equal(hostMessages(view).length, 0);
  await view.teardown();
});

for (const loss of ["timeout", "cancellation"]) {
  test(`two recovery failures (${loss}) do not exhaust exact recovery on the same card`, async () => {
    const view = await boundView();
    await view.reject(view.calls("get_agent_continuation_state")[0]);
    for (let round = 0; round < 2; round++) {
      const recovery = view.calls("recover_agent_continuation_endpoint")[round];
      assert.ok(recovery);
      if (loss === "timeout") await view.fireTimers(10000);
      else await view.reject(recovery, { code: -32800, message: "Request cancelled" });
    }
    assert.equal(view.calls("recover_agent_continuation_endpoint").length, 2);
    await view.fireTimers(3000);
    await view.reject(view.calls("get_agent_continuation_state").at(-1));
    assert.equal(view.calls("recover_agent_continuation_endpoint").length, 2);
    view.advanceTime(30000);
    await view.fireTimers(3000);
    await view.reject(view.calls("get_agent_continuation_state").at(-1));
    const attempts = view.calls("recover_agent_continuation_endpoint");
    assert.equal(attempts.length, 3);
    assert.deepEqual(businessArgs(attempts[2]), businessArgs(attempts[0]));
    await view.reply(attempts[2], toolResult(replacementOutput()));
    assert.equal(view.calls("bind_agent_continuation").length, 2);
    assert.equal(hostMessages(view).length, 0);
    await view.teardown();
  });
}

test("definitive Host recovery refusal does not re-arm endpoint recovery", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  const original = view.calls("recover_agent_continuation_endpoint")[0];
  await view.reject(original, { code: -32601, message: "Method not found" });
  view.advanceTime(30000);
  await view.fireTimers(3000);
  await view.reject(view.calls("get_agent_continuation_state").at(-1));
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 1);
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(hostMessages(view).length, 0);
  await view.teardown();
});

test("healthy heartbeat permits a later expiry probe on the same long-lived card", async () => {
  const view = await boundView();
  await view.reject(view.calls("get_agent_continuation_state")[0]);
  await view.reply(view.calls("recover_agent_continuation_endpoint")[0], toolResult({
    agent_continuation: projection,
    endpoint_recovery: { kind: "controller_live", replacement: null, successor_needs_recovery: false },
  }));
  assert.equal(view.calls("bind_agent_continuation").length, 1, "a live probe cannot replace a controller");
  await view.fireTimers(3000);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({
    agent_continuation: { ...projection, wake: null },
  }));
  await view.fireTimers(3000);
  await view.reject(view.calls("get_agent_continuation_state").at(-1));
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 2);
  await view.reply(view.calls("recover_agent_continuation_endpoint")[1], toolResult(replacementOutput()));
  assert.equal(view.calls("bind_agent_continuation").length, 2);
});

for (const method of ["ui/resource-teardown", "pagehide"]) {
  test(`input-only carrier ${method} stops coordination and unbinds only its exact carrier`, async () => {
    const view = await boundView();
    await view.teardown(method);
    assertAppCallId(view.calls("unbind_agent_continuation")[0]);
    assert.deepEqual(businessArgs(view.calls("unbind_agent_continuation")[0]), { ...input, binding_id: bindingId(view) });
    await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: projection }));
    const count = view.sent.length;
    view.toolInput(input);
    view.toolResult({ agent_continuation: projection });
    await view.visibility(false);
    await view.fireTimers(3000);
    assert.equal(view.sent.length, count);
    assert.equal(view.timers.size, 0);
    assert.equal(hostMessages(view).length, 0);
  });
}

test("input-only background carrier keeps bounded heartbeat cadence", async () => {
  const view = await boundView();
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  await view.visibility(true);
  await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: quiet }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 0);
  await view.fireTimers(15000);
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
});

test("input-only hidden carrier acquires prepares and dispatches exactly once", async () => {
  const view = await boundView();
  await view.visibility(true);
  await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: projection }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  await view.reply(view.calls("acquire_agent_continuation_wake")[0], toolResult({ wake }));
  assert.equal(view.calls("prepare_agent_continuation_wake").length, 1);
  await view.reply(view.calls("prepare_agent_continuation_wake")[0], prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.reply(hostMessages(view)[0], {});
  const finish = view.calls("finish_agent_continuation_wake")[0];
  assert.equal(finish.params.arguments.outcome, "dispatch_accepted");
  await view.reply(finish, toolResult({}));
  assert.equal(hostMessages(view).length, 1);
});

test("input-only dispatch never displays its private binding or consume envelope", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake")[0], toolResult({ wake }));
  const consume_token = `wc_wake_consume_zMzMzMzMzMzMzMzMzMzMzA`;
  const automatic_message = `Exact test continuation consume_token=${consume_token}`;
  await view.reply(view.calls("prepare_agent_continuation_wake")[0], prepared(wake, automatic_message));
  assert.equal(hostMessages(view)[0].params.content[0].text, automatic_message);
  const displayed = Object.values(view.nodes).map(node => node.textContent).join("\n");
  for (const secret of [bindingId(view), consume_token, automatic_message]) assert.ok(!displayed.includes(secret));
});

for (const stage of ["bind", "state"]) {
  test(`a conflicting authoritative ${stage} response cannot retarget the carrier`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    await view.initialize();
    view.toolInput(input);
    if (stage === "state") {
      await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: projection }));
    }
    await view.reply(view.calls(stage === "bind" ? "bind_agent_continuation" : "get_agent_continuation_state")[0], toolResult(
      { agent_continuation: { ...projection, endpoint_id: conflicts.endpoint_id } },
    ));
    assert.equal(view.nodes.status.textContent, "Connection unavailable. Agent connection could not be verified.");
    assert.equal(view.calls("acquire_agent_continuation_wake").length, 0);
    assert.equal(view.timers.size, 0);
  });
}

for (const outcome of ["success", "error", "timeout"]) {
  for (const early of [true, false]) {
    test(`continuation result ${early ? "before" : "after"} initialize ${outcome}`, async () => {
      const view = app("mcp_agent_continuation_app.html");
      if (early) {
        view.toolResult({ agent_continuation: projection });
        await flush();
        assert.equal(view.calls("bind_agent_continuation").length, 0);
      }
      await view.initialize(outcome);
      if (!early) view.toolResult({ agent_continuation: projection });
      await flush();
      assert.equal(view.nodes.agent.textContent, projection.display_name);
      assert.equal(view.calls("bind_agent_continuation").length, outcome === "success" ? 1 : 0);
    });
  }
}

test("visible to hidden transition during prepare still dispatches exactly once", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  const prepareCall = view.calls("prepare_agent_continuation_wake").at(-1);
  await view.visibility(true);
  await view.reply(prepareCall, prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.reply(hostMessages(view)[0], {});
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "dispatch_accepted");
  assert.equal(hostMessages(view).length, 1);
});

test("hidden to visible transition during Host dispatch never duplicates ui/message", async () => {
  const view = await boundView();
  await view.visibility(true);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.visibility(false);
  assert.equal(hostMessages(view).length, 1);
  await view.reply(hostMessages(view)[0], {});
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "dispatch_accepted");
  assert.equal(hostMessages(view).length, 1);
});

test("teardown before a prepare response never dispatches a Host message", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  const prepareCall = view.calls("prepare_agent_continuation_wake").at(-1);
  await view.teardown();
  await view.reply(prepareCall, prepared());
  assert.equal(hostMessages(view).length, 0);
});

for (const { label, mode, outcome, duration } of [
  { label: "accepted", mode: "accept", outcome: "dispatch_accepted", duration: 37 },
  { label: "rejected", mode: "reject", outcome: "delivery_unknown", duration: 37 },
  { label: "timed out", mode: "timeout", outcome: "delivery_unknown", duration: 60000 },
]) {
  test(`opt-in Host dispatch timing reports ${label} without disclosing the message or changing delivery`, async () => {
    const view = await boundView();
    assert.equal(view.document.getElementById("timing-log").textContent, "", "diagnostics must be disabled by default");
    view.nodes["timing-toggle"].onclick();
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
    const sensitiveMessage = "PRIVATE_CONTINUATION_MESSAGE_CONTENT";
    await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared(wake, sensitiveMessage));

    assert.equal(hostMessages(view).length, 1);
    const hostMessage = hostMessages(view)[0];
    const before = view.nodes["timing-log"].textContent.split("\n").map(JSON.parse);
    const starts = before.filter(event => event.event === "host_dispatch_start");
    assert.equal(starts.length, 1);
    assert.deepEqual(Object.keys(starts[0]).sort(), ["at_ms", "event", "hidden"]);
    if (mode === "timeout") {
      await view.fireTimers(60000);
    } else {
      view.advanceTime(duration);
      if (mode === "reject") {
        await view.reject(hostMessage, { code: -32000, message: "PRIVATE_HOST_ERROR" });
      } else {
        await view.reply(hostMessage, {});
      }
    }
    const finish = view.calls("finish_agent_continuation_wake").at(-1);
    assert.equal(finish.params.arguments.outcome, outcome);
    assert.equal(hostMessages(view).length, 1, "diagnostics must not repeat an unknown delivery");

    const logged = view.nodes["timing-log"].textContent;
    const events = logged.split("\n").map(JSON.parse);
    const results = events.filter(event => event.event === "host_dispatch_result");
    assert.equal(results.length, 1);
    assert.deepEqual(Object.keys(results[0]).sort(), ["at_ms", "duration_ms", "event", "hidden", "outcome"]);
    assert.equal(results[0].outcome, outcome);
    assert.equal(results[0].duration_ms, duration);
    assert.ok(!logged.includes(sensitiveMessage));
    assert.ok(!logged.includes("PRIVATE_HOST_ERROR"));
    assert.ok(!logged.includes(wake.wake_id));
    assert.ok(!logged.includes(wake.attempt_id));
  });
}

test("Host dispatch rejection after prepare is unknown and never resent", async () => {
  const view = await boundView();
  await view.visibility(true);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.reject(hostMessages(view)[0]);
  const finish = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(finish.params.arguments.outcome, "delivery_unknown");
  await view.reply(finish, toolResult({}));
  assert.equal(hostMessages(view).length, 1);
});

for (const hostReply of [
  { isError: true }, { isError: "false" }, null, [],
]) {
  test(`resolved ui/message response ${JSON.stringify(hostReply)} never marks Host acceptance or retries`, async () => {
    const view = await boundView();
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
    await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
    assert.equal(hostMessages(view).length, 1);
    await view.reply(hostMessages(view)[0], hostReply);
    const finish = view.calls("finish_agent_continuation_wake").at(-1);
    assert.equal(finish.params.arguments.outcome, "delivery_unknown");
    await view.reply(finish, toolResult({}));
    await view.fireTimers(3000);
    assert.equal(hostMessages(view).length, 1);
  });
}

for (const { label, reply, error, expectedIssue } of [
  { label: "explicit isError rejection", reply: { isError: true }, expectedIssue: "Host reported rejection" },
  { label: "unsupported ui/message", error: { code: -32601, message: "PRIVATE_HOST_ERROR" }, expectedIssue: "Host does not recognize ui/message" },
  { label: "unknown RPC transport error", error: { code: -32000, message: "PRIVATE_HOST_ERROR" }, expectedIssue: "Host transport error" },
]) {
  test(`unknown dispatch shows only a closed diagnostic for ${label}, never resending`, async () => {
    const view = await boundView();
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
    await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared(wake, "PRIVATE_WAKE_MESSAGE"));
    const hostCall = hostMessages(view)[0];
    if (error) await view.reject(hostCall, error);
    else await view.reply(hostCall, reply);
    const finish = view.calls("finish_agent_continuation_wake").at(-1);
    assert.equal(finish.params.arguments.outcome, "delivery_unknown");
    assert.equal(finish.params.arguments.host_issue,
      error?.code === -32601 ? "unsupported" : error ? "transport" : "host_rejected");
    assert.ok(!JSON.stringify(finish.params.arguments).includes("PRIVATE_"));
    await view.reply(finish, toolResult({}));
    await view.fireTimers(3000);
    await view.reply(view.calls("get_agent_continuation_state").at(-1),
      toolResult({ agent_continuation: { ...projection, dispatch_observation: "dispatch_unknown" } }));
    assert.ok(view.nodes.status.textContent.includes(expectedIssue));
    assert.ok(view.nodes.status.textContent.includes("checking recovery · no duplicate send"));
    assert.ok(!view.nodes.status.textContent.includes("PRIVATE_"));
    assert.ok(!view.nodes.status.textContent.includes(wake.wake_id));
    assert.equal(hostMessages(view).length, 1);
  });
}

test("declared text-unavailable Host never binds or calls a legacy alias", async () => {
  let legacyCalls = 0;
  const view = app("mcp_agent_continuation_app.html", { openai: { sendFollowUpMessage() { legacyCalls++; } } });
  await view.reply(view.sent[0], { protocolVersion: "2026-01-26", hostCapabilities: { message: { image: {} } } });
  view.toolInput(input);
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 0);
  assert.equal(hostMessages(view).length, 0);
  assert.equal(legacyCalls, 0);
  assert.equal(view.nodes["host-route"].textContent, "Text messages unavailable");
});

test("advertised standard route never falls back to legacy after rejection", async () => {
  let legacyCalls = 0;
  const view = app("mcp_agent_continuation_app.html", { openai: { sendFollowUpMessage() { legacyCalls++; } } });
  await view.reply(view.sent[0], { protocolVersion: "2026-01-26", hostCapabilities: { message: { text: {} } } });
  view.toolInput(input);
  await flush();
  await view.reply(view.calls("bind_agent_continuation").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.reject(hostMessages(view)[0], { code: -32601, message: "unsupported" });
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "delivery_unknown");
  assert.equal(legacyCalls, 0);
});

test("legacy alias selected before preparation and void reply remains uncertain", async () => {
  const legacyCalls = [];
  const view = app("mcp_agent_continuation_app.html", { openai: {
    sendFollowUpMessage(args) { legacyCalls.push(args.prompt); }
  } });
  await view.initialize();
  view.toolInput(input);
  await flush();
  await view.reply(view.calls("bind_agent_continuation").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  assert.equal(legacyCalls.length, 0);
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.deepEqual(legacyCalls, ["Exact test continuation"]);
  assert.equal(hostMessages(view).length, 0);
  const finish = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(finish.params.arguments.outcome, "delivery_unknown");
  await view.reply(finish, toolResult({}));
  await view.fireTimers(3000);
  assert.equal(legacyCalls.length, 1);
});

test("Host acceptance and uncertain delivery are distinct, without duplicate follow-up", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  await view.reply(hostMessages(view)[0], {isError:false});
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "dispatch_accepted");
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), toolResult({}));
  await view.fireTimers(3000);
  await view.reply(view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: { ...projection, dispatch_observation:"dispatch_accepted" } }));
  assert.equal(view.nodes.status.textContent, "Host accepted follow-up · awaiting a fresh turn");
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: null }));
  await view.fireTimers(3000);
  await view.reply(view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: { ...projection, dispatch_observation:"dispatch_unknown" } }));
  assert.equal(view.nodes.status.textContent, "Host delivery unconfirmed · checking recovery · no duplicate send");
  assert.equal(hostMessages(view).length, 1);
});

test("slow Host acknowledgement beyond ordinary tool timeout still settles the original dispatch", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  const message = hostMessages(view)[0];
  await view.fireTimers(10000);
  assert.equal(view.calls("finish_agent_continuation_wake").length, 0);
  view.advanceTime(20000);
  await view.reply(message, {});
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.outcome, "dispatch_accepted");
  assert.equal(hostMessages(view).length, 1);
});

test("slow Host dispatch renews only the same endpoint without acquiring or dispatching twice", async () => {
  const view = await boundView();
  const initial = view.calls("get_agent_continuation_state").at(-1);
  await view.reply(initial, toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  const message = hostMessages(view)[0];
  const count = view.calls("get_agent_continuation_state").length;
  await view.fireTimers(15000);
  const renewal = view.calls("get_agent_continuation_state").at(-1);
  assert.equal(view.calls("get_agent_continuation_state").length, count + 1);
  assert.deepEqual(businessArgs(renewal), businessArgs(initial));
  await view.reply(renewal, toolResult({ agent_continuation: projection }));
  await view.fireTimers(15000);
  assert.equal(view.calls("get_agent_continuation_state").length, count + 2);
  await view.reply(view.calls("get_agent_continuation_state").at(-1),
    toolResult({ agent_continuation: projection }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  assert.equal(view.calls("prepare_agent_continuation_wake").length, 1);
  assert.equal(hostMessages(view).length, 1);
  await view.reply(message, {});
  const finish = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(finish.params.arguments.outcome, "dispatch_accepted");
  await view.fireTimers(15000);
  assert.equal(view.calls("get_agent_continuation_state").length, count + 2);
  await view.reply(finish, toolResult({}));
  assert.equal(hostMessages(view).length, 1);
  await view.teardown();
});

test("dispatch renewal bridge failure never repeats the prepared message", async () => {
  const view = await boundView();
  const initial = view.calls("get_agent_continuation_state").at(-1);
  await view.reply(initial, toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  const message = hostMessages(view)[0];
  await view.fireTimers(15000);
  await view.reject(view.calls("get_agent_continuation_state").at(-1));
  await view.fireTimers(15000);
  const renewed = view.calls("get_agent_continuation_state").at(-1);
  assert.deepEqual(businessArgs(renewed), businessArgs(initial));
  await view.reply(renewed, toolResult({ agent_continuation: projection }));
  assert.equal(hostMessages(view).length, 1);
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 1);
  await view.reply(message, {});
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), toolResult({}));
  await view.teardown();
});

test("Host dispatch timeout is finished as unknown and the same Attempt is never resent", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  assert.equal(hostMessages(view).length, 1);
  await view.fireTimers(60000);
  const finish = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(finish.params.arguments.outcome, "delivery_unknown");
  assert.equal(finish.params.arguments.host_issue, "timeout");
  await view.reply(finish, toolResult({}));
  await view.fireTimers(3000);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: {
    ...projection, dispatch_observation: "dispatch_unknown",
  } }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: {
    ...wake, dispatch_observation: "dispatch_unknown",
  } }));
  assert.equal(hostMessages(view).length, 1);
});

test("unknown Host issue survives finish retry without another Host message", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  await view.reject(hostMessages(view)[0], {code:-32602, message:"PRIVATE_HOST_ERROR"});
  const first = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(first.params.arguments.host_issue, "invalid_params");
  await view.reject(first);
  await view.fireTimers(3000);
  const retry = view.calls("finish_agent_continuation_wake").at(-1);
  assert.notEqual(retry, first);
  assert.deepEqual(businessArgs(retry), businessArgs(first));
  assert.equal(hostMessages(view).length, 1);
  assert.ok(!JSON.stringify(retry.params.arguments).includes("PRIVATE_HOST_ERROR"));
  await view.reply(retry, toolResult({}));
});

test("finish failure reconciles exact Server claim and resumes watchdog successor without replay", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  await view.reply(hostMessages(view).at(-1), {});
  const rejected = { structuredContent: { success: false, output: {} }, isError: true };
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), rejected);
  await view.fireTimers(3000);
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), rejected);
  const successor = { ...projection, wake: { ...projection.wake, wake_id: `wc_wake_ZmZmZmZmZmZmZmZm` } };
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: successor }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 2);
  // Projection alone is insufficient: Server still returns the old claim.
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: {
    ...wake, dispatch_observation: "dispatch_accepted",
  } }));
  await view.fireTimers(3000);
  const retry = view.calls("finish_agent_continuation_wake").at(-1);
  assert.equal(retry.params.arguments.attempt_id, wake.attempt_id);
  assert.equal(retry.params.arguments.outcome, "dispatch_accepted");
  await view.reply(retry, rejected);
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: successor }));
  assert.equal(view.calls("acquire_agent_continuation_wake").length, 3);
  // Watchdog retires the old durable Wake. A distinct acquired successor
  // proves the old claim no longer owns the single-flight dispatch slot.
  const next = { ...wake, wake_id: successor.wake.wake_id, attempt_id: "wc_wake_attempt_ZmZmZmZmZmZmZmZm" };
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: next }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared(next));
  assert.equal(hostMessages(view).length, 2);
  await view.reply(hostMessages(view).at(-1), {});
  assert.equal(view.calls("finish_agent_continuation_wake").at(-1).params.arguments.attempt_id, next.attempt_id);
});

test("all App coordination survives stripped ToolResult metadata through successor Wakes", async () => {
  const view = await boundView();
  for (let round = 0; round < 3; round++) {
    const currentWake = { ...wake, wake_id: `wc_wake_${String(round + 6).repeat(16)}`, attempt_id: `wc_wake_attempt_${String(round + 6).repeat(16)}` };
    const currentProjection = { ...projection, wake: currentWake };
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: currentProjection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: currentWake }));
    const response = prepared(currentWake);
    response._meta = { "webcodex/agentContinuation": { automatic_message: "Wrong metadata envelope" } };
    await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), response);
    assert.equal(hostMessages(view).length, round + 1);
    assert.equal(hostMessages(view).at(-1).params.content[0].text, response.structuredContent.output.app_protocol.automatic_message);
    await view.reply(hostMessages(view).at(-1), {});
    await view.reply(view.calls("finish_agent_continuation_wake").at(-1), toolResult({}));
    await view.fireTimers(3000);
  }
  view.toolResult({ agent_continuation: projection });
  await flush();
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  await view.teardown();
  const unbind = view.calls("unbind_agent_continuation").at(-1);
  assert.equal(unbind.params.arguments.binding_id, bindingId(view));
  for (const call of view.sent.filter(message => message.method === "tools/call")) {
    assert.equal(call.params.arguments.binding_id, bindingId(view));
  }
  const count = view.sent.length;
  await view.visibility(false);
  await view.fireTimers(3000);
  assert.equal(view.sent.length, count);
  assert.equal(view.timers.size, 0);
});

test("App coordination survives Host stripping structuredContent from View tools/call", async () => {
  const view = app("mcp_agent_continuation_app.html", {
    deliverToolMeta: false,
    deliverToolStructuredContent: false,
  });
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  const bindResult = toolResult({ agent_continuation: projection });
  bindResult.content = [{ type: "text", text: JSON.stringify(bindResult.structuredContent) }];
  await view.reply(bind, bindResult);
  assert.equal(view.nodes.binding.textContent, "Connected");

  const stateResult = toolResult({ agent_continuation: projection });
  stateResult.content = [{ type: "text", text: JSON.stringify(stateResult.structuredContent) }];
  await view.reply(view.calls("get_agent_continuation_state")[0], stateResult);

  const acquireResult = toolResult({ wake });
  acquireResult.content = [{ type: "text", text: JSON.stringify(acquireResult.structuredContent) }];
  await view.reply(view.calls("acquire_agent_continuation_wake")[0], acquireResult);

  const prepareResult = prepared();
  prepareResult.content = [{ type: "text", text: JSON.stringify(prepareResult.structuredContent) }];
  await view.reply(view.calls("prepare_agent_continuation_wake")[0], prepareResult);
  assert.equal(hostMessages(view).length, 1);
  assert.equal(hostMessages(view)[0].params.content[0].text, "Exact test continuation");

  await view.reply(hostMessages(view)[0], {});
  const finishResult = toolResult({});
  finishResult.content = [{ type: "text", text: JSON.stringify(finishResult.structuredContent) }];
  await view.reply(view.calls("finish_agent_continuation_wake")[0], finishResult);
  assert.equal(view.nodes.binding.textContent, "Connected");
});

for (const [shape, wrap] of [
  ["structuredContent value", result => result.structuredContent],
  ["nested CallToolResult", result => ({ result })],
]) {
  test(`bind accepts ${shape} returned by Host bridge`, async () => {
    const view = app("mcp_agent_continuation_app.html");
    await view.initialize();
    view.toolInput(input);
    const response = toolResult({ agent_continuation: projection });
    await view.reply(view.calls("bind_agent_continuation")[0], wrap(response));
    assert.equal(view.nodes.binding.textContent, "Connected");
    assert.equal(view.calls("get_agent_continuation_state").length, 1);
  });
}

test("non-canonical Host structuredContent cannot mask canonical standard content fallback", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const response = toolResult({ agent_continuation: projection });
  const canonical = response.structuredContent;
  response.content = [{ type: "text", text: JSON.stringify(canonical) }];
  response.structuredContent = { agent_continuation: projection };
  await view.reply(view.calls("bind_agent_continuation")[0], response);
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(view.calls("get_agent_continuation_state").length, 1);
});

test("canonical standard content wins over Host-projected nested continuation state", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const response = toolResult({ agent_continuation: projection });
  const canonical = response.structuredContent;
  response.content = [{ type: "text", text: JSON.stringify(canonical) }];
  const projected = { ...projection };
  delete projected.wake;
  delete projected.dispatch_observation;
  response.structuredContent = { success: true, output: { agent_continuation: projected } };
  await view.reply(view.calls("bind_agent_continuation")[0], response);
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(view.calls("get_agent_continuation_state").length, 1);
});

test("malformed bind response keeps correlation diagnostics out of the normal card", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  assertAppCallId(bind);
  await view.reply(bind, {});
  assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
  assert.ok(!view.nodes.status.textContent.includes(appCallId(bind)), "diagnostic correlation stays out of the normal card");
  assert.ok(!view.nodes.status.textContent.includes(input.agent_id));
  assert.ok(!view.nodes.status.textContent.includes(input.endpoint_id));
  assert.ok(!view.nodes.status.textContent.includes(bindingId(view)));
});

test("non-canonical structured result keeps semantic diagnostics out of the normal card", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  await view.reply(bind, { structuredContent: { agent_continuation: projection } });
  assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
  assert.ok(!view.nodes.status.textContent.includes(appCallId(bind)));
  assert.ok(!view.nodes.status.textContent.includes(input.agent_id));
  assert.ok(!view.nodes.status.textContent.includes(input.endpoint_id));
  assert.ok(!view.nodes.status.textContent.includes(bindingId(view)));
});

test("projected continuation state keeps projection diagnostics out of the normal card", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  const projected = { ...projection };
  delete projected.wake;
  await view.reply(bind, { structuredContent: { success: true, output: { agent_continuation: projected } } });
  assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
  assert.ok(!view.nodes.status.textContent.includes(appCallId(bind)));
  assert.ok(!view.nodes.status.textContent.includes(input.agent_id));
  assert.ok(!view.nodes.status.textContent.includes(input.endpoint_id));
  assert.ok(!view.nodes.status.textContent.includes(bindingId(view)));
});

test("Host cancellation keeps bridge diagnostics out of the normal card", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  assertAppCallId(bind);
  const privateMessage = `PRIVATE_HOST_MESSAGE_${input.agent_id}_${bindingId(view)}`;
  await view.reject(bind, { code: -32800, message: privateMessage });
  assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
  assert.ok(!view.nodes.status.textContent.includes(appCallId(bind)));
  assert.ok(!view.nodes.status.textContent.includes(privateMessage));
  assert.ok(!view.nodes.status.textContent.includes(input.agent_id));
  assert.ok(!view.nodes.status.textContent.includes(bindingId(view)));
});

test("published outputSchema projection preserves restart recovery and triggers exactly one rebind", async () => {
  const view = await boundView();
  const originalBinding = bindingId(view);
  const runtimeRestartProjection = {
    ...projection,
    endpoint_lease_expires_at_unix_ms: 1789213200000,
    host_binding: {
      bound: false,
      adapter_kind: null,
      production_auto_resume_available: false,
    },
    wake: projection.wake && {
      wake_id: projection.wake.wake_id,
      state: projection.wake.state,
      revision: projection.wake.revision,
      wait_id: projection.wake.wait_id,
      wait_match_count: projection.wake.wait_match_count,
      wait_match_sequence: projection.wake.wait_match_sequence,
    },
    recovery: { kind: "host_binding_missing_in_process" },
  };
  const projectedRestart = projectContinuationByPublishedSchema(runtimeRestartProjection);
  assert.deepEqual(projectedRestart, runtimeRestartProjection,
    "published schema must not drop the restart recovery observation");

  await view.reply(
    view.calls("get_agent_continuation_state")[0],
    toolResult({ agent_continuation: projectedRestart }),
  );
  assert.equal(view.nodes.binding.textContent, "Reconnecting");
  await view.fireTimers(3000);
  const rebind = view.calls("bind_agent_continuation")[1];
  assert.ok(rebind);
  assert.equal(rebind.params.arguments.binding_id, originalBinding);

  const runtimeOrdinaryProjection = {
    ...runtimeRestartProjection,
    host_binding: {
      bound: true,
      adapter_kind: "mcp_app",
      production_auto_resume_available: true,
    },
    wake: null,
    queued_delivery_count: 0,
    recovery: null,
  };
  const projectedOrdinary = projectContinuationByPublishedSchema(runtimeOrdinaryProjection);
  assert.deepEqual(projectedOrdinary, runtimeOrdinaryProjection);
  await view.reply(rebind, toolResult({ agent_continuation: projectedOrdinary }));
  await view.reply(
    view.calls("get_agent_continuation_state")[1],
    toolResult({ agent_continuation: projectedRestart }),
  );
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 2,
    "schema-preserved recovery remains bounded to one automatic rebind per View");
  assert.equal(hostMessages(view).length, 0);
});

test("server-restart success observation performs one exact bounded rebind and resumes polling", async () => {
  const view = await boundView();
  view.nodes["timing-toggle"].onclick();
  const originalBinding = bindingId(view);
  const state = view.calls("get_agent_continuation_state")[0];
  const restartRecovery = {
    ...projection,
    host_binding: { bound: false },
    recovery: { kind: "host_binding_missing_in_process" },
  };
  await view.reply(state, toolResult({ agent_continuation: restartRecovery }));
  assert.equal(view.nodes.binding.textContent, "Reconnecting");
  assert.equal(view.nodes.status.textContent, "Reconnecting…");
  view.advanceTime(80000);
  await view.fireTimers(3000);
  const rebind = view.calls("bind_agent_continuation")[1];
  assert.ok(rebind, "recoverable loss must issue one fresh bind");
  assert.equal(rebind.params.arguments.binding_id, originalBinding, "View binding identity stays stable");
  assert.deepEqual(businessArgs(rebind), { ...input, binding_id: originalBinding });
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  await view.reply(rebind, toolResult({ agent_continuation: quiet }));
  assert.equal(view.calls("get_agent_continuation_state").length, 2);
  assert.equal(view.calls("get_agent_continuation_state")[1].params.arguments.binding_id, originalBinding);
  await view.reply(view.calls("get_agent_continuation_state")[1], toolResult({ agent_continuation: quiet }));
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(hostMessages(view).length, 0);
  assert.ok(view.nodes["timing-log"].textContent.split("\n").map(JSON.parse).some(event => event.event === "poll_actual" && event.timer_gap_ms === 80000));
});

test("a healthy exact heartbeat rearms one rebind for each independent Server restart", async () => {
  const view = await boundView();
  const originalBinding = bindingId(view);
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  const missing = toolResult({ agent_continuation: {
    ...quiet, host_binding: { bound: false },
    recovery: { kind: "host_binding_missing_in_process" },
  } });
  await view.reply(view.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: quiet }));
  for (let episode = 0; episode < 3; episode++) {
    await view.fireTimers(3000);
    await view.reply(view.calls("get_agent_continuation_state").at(-1), missing);
    await view.fireTimers(3000);
    assert.equal(view.calls("bind_agent_continuation").length, episode + 2,
      "a later independent restart must recover the same View");
    const rebind = view.calls("bind_agent_continuation").at(-1);
    assert.deepEqual(businessArgs(rebind), { ...input, binding_id: originalBinding });
    await view.reply(rebind, toolResult({ agent_continuation: quiet }));
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: quiet }));
    assert.equal(view.nodes.binding.textContent, "Connected");
  }
  assert.equal(hostMessages(view).length, 0, "binding recovery is not a Wake dispatch");
});

test("repeated restart success observation is bounded and does not rebind-loop", async () => {
  const view = await boundView();
  const missing = toolResult({ agent_continuation: {
    ...projection,
    host_binding: { bound: false },
    recovery: { kind: "host_binding_missing_in_process" },
  } });
  await view.reply(view.calls("get_agent_continuation_state")[0], missing);
  await view.fireTimers(3000);
  await view.reply(view.calls("bind_agent_continuation")[1], toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("get_agent_continuation_state")[1], missing);
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 2, "only one recovery rebind is allowed per View");
});

test("recovery marker with a bound Host projection fails closed", async () => {
  const view = await boundView();
  const state = view.calls("get_agent_continuation_state")[0];
  await view.reply(state, toolResult({ agent_continuation: {
    ...projection,
    recovery: { kind: "host_binding_missing_in_process" },
  } }));
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 1);
  assert.equal(view.nodes.status.textContent, "Reconnecting…");
  assert.ok(!view.nodes.status.textContent.includes("projection-recovery-invalid"));
});

test("ChatGPT projection of an isError ToolResult to rpc=-32000 never triggers restart recovery", async () => {
  const view = await boundView();
  const state = view.calls("get_agent_continuation_state")[0];
  const serverFailure = {
    isError: true,
    structuredContent: {
      success: false,
      output: { error_kind: "host_binding_missing_in_process", state_changed: false },
    },
  };
  assert.equal(serverFailure.isError, true, "production Server failure would be projected by Host");
  await view.reject(state, { code: -32000, message: "Host projected failed tools/call" });
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 1);
});

for (const failure of [
  { name: "generic rpc error", kind: "rpc" },
  { name: "endpoint expired business error", kind: "business", error_kind: "endpoint_expired" },
  { name: "stale generation business error", kind: "business", error_kind: "endpoint_generation_stale" },
  { name: "replaced View business error", kind: "business", error_kind: "host_binding_stale" },
]) {
  test(`${failure.name} never triggers recovery rebind`, async () => {
    const view = await boundView();
    const state = view.calls("get_agent_continuation_state")[0];
    if (failure.kind === "rpc") await view.reject(state, { code: -32000, message: "PRIVATE generic bridge failure" });
    else await view.reply(state, { structuredContent: {
      success: false,
      output: { error_kind: failure.error_kind, state_changed: false },
    } });
    await view.fireTimers(3000);
    assert.equal(view.calls("bind_agent_continuation").length, 1);
  });
}

test("heartbeat Host rejection keeps durable state authoritative with exact App call correlation", async () => {
  const view = await boundView();
  const state = view.calls("get_agent_continuation_state")[0];
  assertAppCallId(state);
  const privateMessage = `PRIVATE_HEARTBEAT_ERROR_${input.endpoint_id}`;
  await view.reject(state, { code: -32042, message: privateMessage });
  assert.equal(view.nodes.status.textContent, "Reconnecting…");
  assert.ok(!view.nodes.status.textContent.includes(appCallId(state)));
  assert.ok(!view.nodes.status.textContent.includes(privateMessage));
  assert.ok(!view.nodes.status.textContent.includes(input.endpoint_id));
});

for (const loss of ["timeout", "Host error", "malformed result"]) {
  test(`same View retries bind with the same secure fence after ${loss}`, async () => {
    const view = app("mcp_agent_continuation_app.html", { deliverToolMeta: false });
    await view.initialize();
    view.toolInput(input);
    const first = view.calls("bind_agent_continuation")[0];
    const serverBinding = first.params.arguments.binding_id; // Server committed; reply is lost.
    assert.match(serverBinding, /^wc_host_binding_[A-Za-z0-9_-]{21}[AQgw]$/);
    assertAppCallId(first);
    if (loss === "timeout") await view.fireTimers(10000);
    else if (loss === "Host error") await view.reject(first);
    else await view.reply(first, {});
    assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
    assert.ok(!view.nodes.status.textContent.includes(appCallId(first)), "App call correlation remains server-side by default");
    view.toolResult({ agent_continuation: projection });
    view.toolInput(input);
    await flush();
    assert.equal(view.calls("bind_agent_continuation").length, 1, "no notification-driven tight retry");
    await view.fireTimers(3000);
    const retry = view.calls("bind_agent_continuation")[1];
    assertAppCallId(retry);
    assert.deepEqual(businessArgs(retry), businessArgs(first));
    assert.notEqual(appCallId(retry), appCallId(first), "each Host attempt gets a fresh diagnostic id");
    await view.reply(retry, toolResult({ agent_continuation: projection }, { binding_id: "Wrong metadata fence" }));
    assert.equal(view.nodes.binding.textContent, "Connected");
    assert.equal(view.calls("get_agent_continuation_state")[0].params.arguments.binding_id, serverBinding);
    await view.reply(first, toolResult({ agent_continuation: projection }));
    assert.equal(view.calls("get_agent_continuation_state").length, 1, "late original reply is ignored");
  });
}

test("bind response-loss retries are bounded even with repeated bootstrap notifications", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  for (let round = 0; round < 3; round++) {
    assert.equal(view.calls("bind_agent_continuation").length, round + 1);
    await view.fireTimers(10000);
    await view.fireTimers(3000);
  }
  view.toolInput(input);
  view.toolResult({ agent_continuation: projection });
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 3);
  const recovery = view.calls("recover_agent_continuation_endpoint")[0];
  assert.ok(recovery, "bounded bind loss may perform one authoritative expiry probe");
  assertAppCallId(recovery);
  assert.deepEqual(businessArgs(recovery), { ...input, binding_id: bindingId(view) });
  assert.equal(view.calls("recover_agent_continuation_endpoint").length, 1);
  await view.reply(recovery, toolResult({
    agent_continuation: projection,
    endpoint_recovery: { kind: "controller_live", replacement: null, successor_needs_recovery: false },
    replayed: false,
    state_changed: false,
  }));
  assert.equal(view.nodes.binding.textContent, "Reconnecting");
  assert.equal(view.nodes.status.textContent, "Connection interrupted · retrying…");
  await view.fireTimers(3000);
  assert.equal(view.calls("bind_agent_continuation").length, 3);
  await view.fireTimers(30000);
  const retry = view.calls("bind_agent_continuation")[3];
  assert.ok(retry, "same live View must not become permanently disconnected");
  assert.deepEqual(businessArgs(retry), businessArgs(view.calls("bind_agent_continuation")[0]));
  await view.reply(retry, toolResult({ agent_continuation: { ...projection, wake: null } }));
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(hostMessages(view).length, 0);
  await view.teardown();
  assert.equal(view.calls("unbind_agent_continuation")[0].params.arguments.binding_id, bindingId(view));
});

test("authoritative expired-bind observation survives Host error projection and recovers the exact Endpoint", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const first = view.calls("bind_agent_continuation")[0];
  await view.reply(first, toolResult({ endpoint_recovery_required: true, state_changed: false }));
  const recovery = view.calls("recover_agent_continuation_endpoint")[0];
  assert.ok(recovery, "an authoritative expiry observation must enter recovery immediately");
  assert.deepEqual(businessArgs(recovery), businessArgs(first));
  assert.equal(hostMessages(view).length, 0);
  await view.reply(recovery, toolResult(replacementOutput()));
  const rebound = view.calls("bind_agent_continuation")[1];
  assert.ok(rebound);
  assert.equal(rebound.params.arguments.expected_controller_generation, 2);
  await view.reply(rebound, toolResult({ agent_continuation: { ...replacementOutput().agent_continuation, wake: null, host_binding: { bound: true } } }));
  assert.equal(view.nodes.binding.textContent, "Connected");
  assert.equal(hostMessages(view).length, 0);
});

test("exhausted initial bind checks natural expiry after a live lease", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  for (let round = 0; round < 3; round++) {
    await view.fireTimers(10000);
    await view.fireTimers(3000);
  }
  const first = view.calls("recover_agent_continuation_endpoint")[0];
  assert.ok(first);
  const live = { ...projection, endpoint_lease_expires_at_unix_ms: Date.now() + 120000 };
  const noOp = toolResult({ agent_continuation: live,
    endpoint_recovery: { kind: "controller_live", replacement: null, successor_needs_recovery: false },
    state_changed: false });
  await view.reply(first, noOp);
  await view.fireTimers(30000);
  const expiredBind = view.calls("bind_agent_continuation")[3];
  assert.ok(expiredBind);
  await view.reply(expiredBind, { structuredContent: { success: false, output: { error_kind: "endpoint_expired" } } });
  const next = view.calls("recover_agent_continuation_endpoint")[1];
  assert.ok(next, "a live initial-bind failure must not permanently suppress natural expiry recovery");
  assert.deepEqual(businessArgs(next), businessArgs(first));
  assert.equal(view.calls("bind_agent_continuation").length, 4);
  await view.reply(next, toolResult(replacementOutput()));
  assert.equal(view.calls("bind_agent_continuation").length, 5);
  assert.equal(view.calls("bind_agent_continuation")[4].params.arguments.expected_controller_generation, 2);
  assert.equal(hostMessages(view).length, 0);
});

for (const crypto of [undefined, {}, { getRandomValues() { throw new Error("unavailable"); } }]) {
  test(`secure random unavailable fails closed (${typeof crypto?.getRandomValues})`, async () => {
    const view = app("mcp_agent_continuation_app.html", { crypto: crypto ?? null });
    await view.initialize();
    view.toolInput(input);
    await flush();
    assert.equal(view.calls("bind_agent_continuation").length, 0);
    assert.equal(view.nodes.binding.textContent, "Unavailable");
    assert.equal(view.timers.size, 0);
  });
}

for (const invalid of [
  { structuredContent: { success: false, output: { agent_continuation: projection } } },
  { ...toolResult({ agent_continuation: projection }), isError: true },
  toolResult({ agent_continuation: { ...projection, host_binding: { bound: false } } }),
]) {
  test("bind cannot accept business failure or an unbound projection", async () => {
    const view = app("mcp_agent_continuation_app.html");
    await view.initialize();
    view.toolInput(input);
    await view.reply(view.calls("bind_agent_continuation")[0], invalid);
    assert.equal(view.calls("get_agent_continuation_state").length, 0);
    assert.notEqual(view.nodes.binding.textContent, "Connected");
  });
}

for (const loss of ["timeout", "missing", "wrong type", "blank", "oversized", "wrong Attempt", "business failure"]) {
  test(`prepare ${loss} reconciles delivery_unknown without a second prepare or Host turn`, async () => {
    const view = await boundView();
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
    if (loss === "timeout") await view.fireTimers(10000);
    else {
      const response = prepared();
      const output = response.structuredContent.output;
      if (loss === "missing") delete output.app_protocol;
      if (loss === "wrong type") output.app_protocol.automatic_message = {};
      if (loss === "blank") output.app_protocol.automatic_message = "  ";
      if (loss === "oversized") output.app_protocol.automatic_message = "x".repeat(1537);
      if (loss === "wrong Attempt") output.attempt_id = `wc_wake_attempt_7u7u7u7u7u7u7u7u`;
      if (loss === "business failure") response.structuredContent.success = false;
      await view.reply(view.calls("prepare_agent_continuation_wake")[0], response);
    }
    assert.equal(hostMessages(view).length, 0);
    // First reconciliation can itself time out: the next poll still owns recovery.
    await view.fireTimers(10000);
    await view.fireTimers(3000);
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: {
      ...projection, dispatch_observation: "dispatch_prepared",
    } }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: {
      ...wake, dispatch_observation: "dispatch_prepared",
    } }));
    const finish = view.calls("finish_agent_continuation_wake").at(-1);
    assert.equal(finish.params.arguments.outcome, "delivery_unknown");
    await view.reply(finish, toolResult({}));
    await view.fireTimers(3000);
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: {
      ...projection, dispatch_observation: "dispatch_unknown",
    } }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake: {
      ...wake, dispatch_observation: "dispatch_unknown",
    } }));
    assert.equal(view.calls("prepare_agent_continuation_wake").length, 1);
    assert.equal(hostMessages(view).length, 0);
  });
}

test("superseded card remains standby without stealing dispatch and recovers after successor loss", async () => {
  const first = await boundView();
  const second = await boundView();
  const oldState = first.calls("get_agent_continuation_state")[0];
  await first.reply(oldState, toolResult({ view_superseded: true }));
  assert.equal(first.nodes.binding.textContent, "Superseded");
  assert.equal(first.nodes.status.textContent, "Another card is active · standby recovery");
  await first.intersection(false);
  await first.intersection(true);
  await first.visibility(false);
  await first.fireTimers(30000);
  const standby = first.calls("bind_agent_continuation").at(-1);
  assert.equal(standby.params.arguments.standby, true);
  await first.reply(standby, toolResult({ view_superseded: true, state_changed: false }));
  assert.equal(first.calls("acquire_agent_continuation_wake").length, 0);
  assert.equal(hostMessages(first).length, 0);
  await second.reply(second.calls("get_agent_continuation_state")[0],
    toolResult({ agent_continuation: projection }));
  assert.equal(second.nodes.binding.textContent, "Connected");
  assert.equal(second.calls("acquire_agent_continuation_wake").length, 1);
  await second.teardown();
  await first.fireTimers(30000);
  const recovery = first.calls("bind_agent_continuation").at(-1);
  assert.notEqual(recovery.id, standby.id);
  assert.equal(recovery.params.arguments.standby, true);
  await first.reply(recovery, toolResult({ agent_continuation: projection, state_changed: true }));
  assert.equal(first.nodes.binding.textContent, "Connected");
  await first.reply(first.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  assert.equal(first.calls("acquire_agent_continuation_wake").length, 1);
  assert.equal(hostMessages(first).length, 0);
});

for (const stage of ["state", "acquire", "finish"]) {
  test(`duplicate View replacement rejects stale ${stage} and preserves new View on old teardown`, async () => {
    const first = await boundView();
    if (stage !== "state") {
      await first.reply(first.calls("get_agent_continuation_state")[0], toolResult({ agent_continuation: projection }));
    }
    if (stage === "finish") {
      await first.reply(first.calls("acquire_agent_continuation_wake")[0], toolResult({ wake }));
      await first.reply(first.calls("prepare_agent_continuation_wake")[0], prepared());
      await first.reply(hostMessages(first)[0], {});
    }
    const name = stage === "state" ? "get_agent_continuation_state" : `${stage}_agent_continuation_wake`;
    const stale = first.calls(name).at(-1);
    const second = await boundView();
    assert.notEqual(bindingId(first), bindingId(second));
    let current = bindingId(second);
    // The Rust controller tests own authoritative replacement semantics. This
    // Host fixture checks the shipped View's behavior when in-flight calls lose.
    assert.notEqual(stale.params.arguments.binding_id, current);
    await first.reply(stale, { structuredContent: { success: false, output: { error_kind: "host_binding_stale" } } });
    await first.teardown();
    const unbind = first.calls("unbind_agent_continuation")[0];
    if (unbind.params.arguments.binding_id === current) current = null;
    assert.equal(current, bindingId(second));
    const messages = hostMessages(first).length;
    await first.fireTimers(3000);
    assert.equal(hostMessages(first).length, messages);
    for (let round = 0; round < 2; round++) {
      const state = second.calls("get_agent_continuation_state").at(-1);
      assert.equal(state.params.arguments.binding_id, current);
      await second.reply(state, toolResult({ agent_continuation: { ...projection, wake: null } }));
      await second.fireTimers(3000);
    }
    assert.equal(second.calls("get_agent_continuation_state").length, 3);
    assert.equal(second.nodes.binding.textContent, "Connected");
  });
}

test("Agent Wait sparse reference still requires the exact durable target on App refresh", async () => {
  const view = app("mcp_agent_continuation_app.html");
  await view.initialize();
  view.toolInput(input);
  const quiet = { ...projection, wake: null, queued_delivery_count: 0 };
  view.toolResult({ agent_wait: { wait_id: waitId, state: "waiting" }, agent_continuation: quiet });
  await view.reply(view.calls("bind_agent_continuation")[0], toolResult({ agent_continuation: quiet }));
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: quiet }));
  await view.reply(view.calls("get_agent_wait_state").at(-1), toolResult({ agent_wait: {
    ...waitingWait, target_agent_id: `wc_dagent_qqqqqqqqqqqqqqqq`,
  } }));
  assert.equal(view.nodes.binding.textContent, "Unavailable");
  assert.equal(view.nodes.status.textContent, "Invalid or conflicting Wait identity");
  assert.notEqual(view.nodes.waitSummary?.hidden, false);
  assert.equal(hostMessages(view).length, 0);
});

test("Agent opt-in timing stays local, bounded and clears across remount", async () => {
  const view = app("mcp_agent_continuation_app.html");
  view.nodes["timing-toggle"].onclick();
  await view.initialize();
  view.toolInput(input);
  const bind = view.calls("bind_agent_continuation")[0];
  view.advanceTime(9000);
  await view.reject(bind);
  for (let i = 0; i < 80; i++) await view.visibility(i % 2 === 0);
  const events = view.nodes["timing-log"].textContent.split("\n").map(JSON.parse);
  assert.equal(events.length, 64);
  assert.ok(events.every(event => typeof event.hidden === "boolean"));
  assert.ok(!view.nodes["timing-log"].textContent.includes(projection.display_name));
  await view.teardown();
  assert.equal(hostMessages(view).length, 0);
  assert.equal(view.timers.size, 0);
  const remount = app("mcp_agent_continuation_app.html");
  assert.equal(remount.document.getElementById("timing-log").textContent, "");
  await remount.teardown();
});

const timingEvents = view => view.nodes["timing-log"].textContent.split("\n").filter(Boolean).map(JSON.parse);

for (const result of ["accepted", "error", "cancelled", "timeout", "teardown"]) {
  test(`opt-in Host dispatch timing records ${result} with closed outcomes and no private data`, async () => {
    const view = await boundView();
    view.nodes["timing-toggle"].onclick();
    await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
    await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
    const token = "wc_wake_consume_zMzMzMzMzMzMzMzMzMzMzA";
    const message = `PRIVATE automatic message consume_token=${token}`;
    await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared(wake, message));
    const hostCall = hostMessages(view)[0];
    assert.ok(hostCall);
    assert.equal(timingEvents(view).filter(event => event.event === "host_dispatch_start").length, 1);
    await view.visibility(true);
    await view.visibility(false);
    if (result === "timeout") await view.fireTimers(60_000);
    else {
      view.advanceTime(2_300);
      if (result === "accepted") await view.reply(hostCall, {});
      else if (result === "teardown") await view.teardown();
      else await view.reject(hostCall, { code: result === "cancelled" ? -32800 : -32000, message: `PRIVATE error ${token}` });
    }
    const finished = timingEvents(view).filter(event => ["host_dispatch_complete", "host_dispatch_error"].includes(event.event));
    assert.equal(finished.length, 1);
    assert.equal(finished[0].duration_ms, result === "timeout" ? 60_000 : 2_300);
    assert.equal(finished[0].outcome, result === "accepted" ? "dispatch_accepted" : "delivery_unknown");
    assert.equal(finished[0].event, result === "accepted" ? "host_dispatch_complete" : "host_dispatch_error");
    if (result !== "accepted") assert.equal(finished[0].failure_kind,
      result === "timeout" ? "bridge-timeout" : ["cancelled", "teardown"].includes(result) ? "bridge-cancelled" : "bridge-error");
    if (result !== "teardown") {
      const finish = view.calls("finish_agent_continuation_wake").at(-1);
      assert.equal(finish.params.arguments.outcome, finished[0].outcome);
      await view.reply(finish, toolResult({}));
    }
    await view.reply(hostCall, {}); // A late/duplicate ACK is inert.
    assert.equal(hostMessages(view).length, 1);
    assert.equal(timingEvents(view).filter(event => event.event === finished[0].event).length, 1);
    const log = view.nodes["timing-log"].textContent;
    for (const secret of [token, message, "PRIVATE error", bindingId(view), wake.wake_id, wake.attempt_id, projection.display_name]) {
      assert.ok(!log.includes(secret), `timing ring must omit ${secret}`);
    }
    view.nodes["timing-toggle"].onclick();
    assert.equal(view.nodes["timing-log"].textContent, "");
    await view.teardown();
    assert.equal(view.timers.size, 0);
  });
}

test("Host dispatch timing remains off by default without an additional RPC", async () => {
  const view = await boundView();
  await view.reply(view.calls("get_agent_continuation_state").at(-1), toolResult({ agent_continuation: projection }));
  await view.reply(view.calls("acquire_agent_continuation_wake").at(-1), toolResult({ wake }));
  await view.reply(view.calls("prepare_agent_continuation_wake").at(-1), prepared());
  await view.reply(hostMessages(view)[0], {});
  await view.reply(view.calls("finish_agent_continuation_wake").at(-1), toolResult({}));
  assert.equal(view.document.getElementById("timing-log").textContent, "");
  assert.deepEqual(view.sent.filter(message => message.method === "tools/call").map(message => message.params.name), [
    "bind_agent_continuation", "get_agent_continuation_state", "acquire_agent_continuation_wake",
    "prepare_agent_continuation_wake", "finish_agent_continuation_wake",
  ]);
  await view.teardown();
});
