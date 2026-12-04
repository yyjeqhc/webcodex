# Continuation status and controller checkpoints

[中文](continuation-status.zh-CN.md)

Goal Plan and Runtime Console show **Continuation conditions** separately from
Host delivery and Fresh turn. Ready means the existing operator declaration and
exact live authorized carrier satisfy the current readiness checks. It does not
guarantee a new turn: the chat application can delay dispatch or require user
confirmation. Not ready does not prohibit an ordinary manual continuation.
`accepted` is Host delivery acknowledgement; only the exact Wake consume proves
that this continuation turn ran. No new readiness field, authority or scheduler
is introduced.

For a controller that needs all selected workers, use the existing Goal-scoped
`AgentWait(mode=all)`: correlate exact Tasks and register the Wait **before**
starting execution. Partial terminals retain their individual facts without
per-Task controller Wakes; the final match creates one Wait Wake. Execution
Wakes remain separate. Reconcile `delivery_unknown` without another blind send.

## Message-scoped carriers

Agent continuation v33 treats a View as replaceable, not a session-long Host.
Viewport exit alone does not withdraw authority; viewport reentry and document
resume prompt an immediate exact reconciliation when runnable. Browser freeze
and BFCache suspension independently fence new dispatch. Teardown only unbinds
the exact View, and the durable Wake remains Server-owned.

After a successful atomic Goal handoff, stop using the predecessor Attempt and
reuse the already-mounted Agent Continuation View for this exact Endpoint and Host
Window. The same card polls and handles subsequent Wakes. Do **not** call
`present_agent_continuation` after each Wake, resumed turn, Task handoff, or Goal
checkpoint. Present once during initial setup, or only when no live View exists
in the current Host Window (for example, after actual iframe teardown/reopen or
an authorized Endpoint replacement). When re-presentation is genuinely needed,
use the current `agent_continuation_ref`; on older Servers, read the exact
controller with `list_agent_identities(agent_id)` first. An explicit null means
no live presentation selector is available; it does not invalidate a committed
handoff. A previously bound View that observes an authoritative `view_superseded`
success response stops polling permanently, without unbinding the successor.
This response does not renew the old carrier. Do not rotate an Endpoint merely
to refresh its View. Missing current ref, unavailable presentation or rejected
binding is a blocker, not proof of resumption. No automatic resend after an
uncertain dispatch.

For live acceptance, test 30 consecutive exact consumed Wakes using the same
original card, with **zero additional cards**. Repeat with scrolling the card
out/in, background tabs, freeze/resume, and iframe unmount/remount. If the View
is genuinely lost, verify one deliberate re-presentation and correct rebinding.
Record View lifecycle, generation, exact Wake consumption and absence of duplicate
work. A headless fixture or successful bind alone cannot establish ChatGPT
rendering or unattended scheduling behavior.

## ChatGPT acceptance

Using an explicitly configured test controller, present its continuation card
and end the setup turn. On a later turn present an exact Goal Plan. Check that
Ready does not claim zero-click execution. Trigger one authorized test update;
inspect Host delivery and Fresh turn separately. If the Host asks for Send,
confirm deliberately, then verify that the resumed turn consumes the exact Wake.
For an ALL checkpoint, complete one of two selected workers: no controller
follow-up should occur until both have completed. Do not use production work.

Local DOM/React tests verify the wording and distinct acceptance/consume fields;
Store tests verify ALL attention suppression. They do not establish live Host
scheduling or modal frequency.
