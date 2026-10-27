# Design states and accessibility notes

Every cell of the desktop state matrix, in the system's voice, with the notice primitive that carries it. Copy is named by its constant in `apps/desktop/src/copy.ts` (the strings live only there); this file never repeats them. Each row's last column is the case name in `apps/desktop/src/states.test.tsx`, which renders the cell through the whole app from bridge-mock fixtures (`apps/desktop/src/test/world.tsx`) and asserts the exact copy inside the named primitive. The same test reads this file: a cell without a row here, a copy constant a row does not name, or a primitive a row gets wrong fails the suite.

Voice: plain and warm; no exclamation marks, no emoji, no illustrations. The warmth is type, spacing and sentences.

## Primitives

- **status bar**: one full-width strip under the header, one condition at a time by priority, persistent until the condition clears, its one action inline. `role="status"`, `aria-live="polite"`.
- **toast**: bottom-left, 4 s, at most two, for a completed action. Lives in a labelled region (`copy.notices.regionLabel`) with `aria-live="polite"`.
- **modal**: in the webview, for data-safety choices only. `role="dialog"`, `aria-modal`, labelled by its title; Tab is trapped, Esc cancels, focus returns to the opener, the rest of the app is `inert`.
- **inline**: everything else: a headline in its section (`components/EmptyState.tsx` for empty and first-run cells), an error line with its action, a validation message under its field.

## Matrix

| Screen | State | Location | Headline, body and CTA | Primitive | Component | Test |
|---|---|---|---|---|---|---|
| Live Workspace | first-run | session card, checklist and Start notes | `copy.live.setup.title`, `copy.live.setup.key`, `copy.live.setup.extension`, `copy.live.setup.extensionHint`, `copy.live.setup.noProfile`, `copy.live.setup.approveNow`, `copy.live.setup.noKey` | inline | live/FirstRun.tsx, live/StartNotes.tsx | `live.first-run` |
| Live Workspace | empty | studio rail | `copy.live.rail.emptyTitle`, `copy.live.rail.emptyBody`, `copy.live.session.start`, `copy.live.rail.addTask`, `copy.live.rail.yesterday` | inline | studio/StudioRail.tsx, components/EmptyState.tsx | `live.empty` |
| Live Workspace | empty · feed while recording | feed column | `copy.feed.empty` | inline | live/Feed.tsx, components/EmptyState.tsx | `live.empty.feed` |
| Live Workspace | loading · header pill | header status pill | `copy.session.linking` | inline | components/StatusPill.tsx | `live.loading.connecting` |
| Live Workspace | loading · summarising | studio rail | `copy.studio.progress.batch`, `copy.studio.progress.cancel` | inline | studio/StudioRail.tsx (SummaryProgress) | `live.loading.batch-progress` |
| Live Workspace | loading · cancel spills batches | status bar | `copy.notices.conditions.frames_waiting.other` | status bar | notices/NoticeHost.tsx | `live.loading.cancel-spills` |
| Live Workspace | partial · draft regenerating | studio draft, top ribbon | `copy.studio.regenerate.ribbon` | inline | studio/ReportStudio.tsx | `live.partial.regenerating` |
| Live Workspace | partial · frames waiting | status bar | `copy.notices.conditions.frames_waiting.other` | status bar | notices/NoticeHost.tsx | `live.partial.frames-waiting` |
| Live Workspace | partial · capture cap | status bar | `copy.notices.conditions.capture_cap` | status bar | notices/NoticeHost.tsx | `live.partial.capture-cap` |
| Live Workspace | error · keystore locked | status bar | `copy.notices.conditions.keystore_locked`, `copy.notices.actions.retry` | status bar | notices/NoticeHost.tsx | `live.error.keystore-locked` |
| Live Workspace | error · disk full | status bar | `copy.notices.conditions.disk_full`, `copy.notices.actions.retry` | status bar | notices/NoticeHost.tsx | `live.error.disk-full` |
| Live Workspace | error · extension gone | status bar | `copy.notices.conditions.extension.gone` | status bar | notices/NoticeHost.tsx | `live.error.extension-gone` |
| Live Workspace | error · extension not paired | status bar | `copy.notices.conditions.extension.not_paired`, `copy.notices.actions.repair` | status bar | notices/NoticeHost.tsx | `live.error.extension-not-paired` |
| Live Workspace | error · API key rejected | status bar | `copy.notices.conditions.api_key.rejected`, `copy.notices.actions.openSettings` | status bar | notices/NoticeHost.tsx | `live.error.api-key-rejected` |
| Live Workspace | error · credits exhausted | status bar | `copy.notices.conditions.credits_exhausted`, `copy.notices.actions.openOpenRouter` | status bar | notices/NoticeHost.tsx | `live.error.credits-exhausted` |
| Live Workspace | error · pass 2 failed | studio, above the kept draft | `copy.studio.failed.body`, `copy.studio.failed.retry` | inline | studio/ReportStudio.tsx | `live.error.pass2-failed` |
| Live Workspace | error · batch failed_permanent | feed, above the rows | `copy.feed.failed.title`, `copy.feed.failed.retry`, `copy.feed.failed.useFallback`, `copy.feed.failed.discard` | inline | live/FailedBatchNotice.tsx | `live.error.batch-failed` |
| Live Workspace | success · Copy for Email | toast and the draft header mark | `copy.studio.toasts.copied` | toast | studio/ExportBar.tsx, studio/ReportStudio.tsx | `live.success.copy` |
| Live Workspace | success · Export Markdown | toast after the GTK save dialog | `copy.studio.toasts.exported` | toast | studio/ExportBar.tsx | `live.success.export` |
| Live Workspace | evidence · captured | evidence line under the status pill | `copy.evidence.captured` | inline | live/EvidenceLine.tsx | `live.evidence.captured` |
| Live Workspace | evidence · captured-profile | evidence line under the status pill | `copy.evidence.captured`, `copy.evidence.profile` | inline | live/EvidenceLine.tsx | `live.evidence.captured-profile` |
| Live Workspace | evidence · hidden-no-work-signal | evidence line under the status pill | `copy.evidence.hidden.no_work_signal` | inline | live/EvidenceLine.tsx | `live.evidence.hidden-no-work-signal` |
| Live Workspace | evidence · hidden-not-approved | evidence line under the status pill | `copy.evidence.hidden.not_approved` | inline | live/EvidenceLine.tsx | `live.evidence.hidden-not-approved` |
| Live Workspace | evidence · hidden-helper-offline | evidence line under the status pill | `copy.evidence.hidden.helper_offline` | inline | live/EvidenceLine.tsx | `live.evidence.hidden-helper-offline` |
| Live Workspace | evidence · hidden-app | evidence line under the status pill | `copy.evidence.hidden.hidden_app` | inline | live/EvidenceLine.tsx | `live.evidence.hidden-app` |
| Live Workspace | evidence · hidden-self | evidence line under the status pill | `copy.evidence.hidden.self` | inline | live/EvidenceLine.tsx | `live.evidence.hidden-self` |
| Live Workspace | evidence · waiting | evidence line under the status pill | `copy.evidence.waiting` | inline | live/EvidenceLine.tsx | `live.evidence.waiting` |
| Live Workspace | evidence · away | evidence line under the status pill | `copy.evidence.away` | inline | live/EvidenceLine.tsx | `live.evidence.away` |
| Live Workspace | evidence · paused-keystore | evidence line under the status pill | `copy.evidence.paused.keystore_locked` | inline | live/EvidenceLine.tsx | `live.evidence.paused-keystore` |
| Live Workspace | evidence · paused-key-missing | evidence line under the status pill | `copy.evidence.paused.key_missing` | inline | live/EvidenceLine.tsx | `live.evidence.paused-key-missing` |
| Live Workspace | evidence · paused-key-rejected | evidence line under the status pill | `copy.evidence.paused.key_rejected` | inline | live/EvidenceLine.tsx | `live.evidence.paused-key-rejected` |
| Live Workspace | evidence · paused-spending-cap | evidence line under the status pill | `copy.evidence.paused.spending_cap` | inline | live/EvidenceLine.tsx | `live.evidence.paused-spending-cap` |
| Live Workspace | evidence · paused-disk-full | evidence line under the status pill | `copy.evidence.paused.disk_full` | inline | live/EvidenceLine.tsx | `live.evidence.paused-disk-full` |
| Live Workspace | crash / next launch | status bar | `copy.notices.conditions.frames_lost.crash`, `copy.notices.actions.dismiss` | status bar | notices/NoticeHost.tsx | `live.crash` |
| Live Workspace | feed row · captured | feed row | `copy.feed.chips.captured` | inline | live/FeedRow.tsx | `live.feed.captured` |
| Live Workspace | feed row · hidden with reason chip | feed row | `copy.feed.hiddenRow`, `copy.feed.chips.no_work_signal` | inline | live/FeedRow.tsx | `live.feed.hidden` |
| Live Workspace | feed row · consecutive hidden rows folded | feed row | `copy.feed.folded`, `copy.feed.chips.hidden_app` | inline | live/FeedRow.tsx | `live.feed.folded` |
| Live Workspace | manual task · name | offline task card, under the field | `copy.live.offline.nameRequired` | inline | live/OfflineTaskCard.tsx | `live.validation.name` |
| Live Workspace | manual task · minutes | offline task card, under the field | `copy.live.offline.minutesRange` | inline | live/OfflineTaskCard.tsx | `live.validation.minutes` |
| Live Workspace | picker hand-off · picking | status bar | `copy.notices.conditions.picking` | status bar | notices/NoticeHost.tsx | `live.picker.bar` |
| Live Workspace | picker hand-off · on return | toast | `copy.privacy.hidden.hiddenToast` | toast | privacy/HiddenApps.tsx | `live.picker.toast` |
| Live Workspace | window close while recording · no tray | modal | `copy.window.quit.title`, `copy.window.quit.body`, `copy.window.quit.confirm`, `copy.window.quit.cancel` | modal | App.tsx (CloseRequested) | `live.close.modal` |
| Live Workspace | window close while summarising | modal | `copy.window.quit.bodySummarizing`, `copy.window.quit.cancelSummarizing` | modal | App.tsx (CloseRequested) | `live.close.modal-summarizing` |
| Privacy | first-run | helper strip and pairing list | `copy.privacy.profiles.empty`, `copy.privacy.helper.notInstalled`, `copy.privacy.helper.install` | inline | privacy/HelperStrip.tsx, privacy/PairingList.tsx | `privacy.first-run` |
| Privacy | empty · rules | project rules section | `copy.privacy.rules.empty` | inline | privacy/RulesEditor.tsx | `privacy.empty.rules` |
| Privacy | empty · hidden apps | hidden apps section | `copy.privacy.hidden.empty`, `copy.privacy.hidden.choose` | inline | privacy/HiddenApps.tsx | `privacy.empty.hidden-apps` |
| Privacy | partial · profiles asking to pair | profile lists | `copy.privacy.profiles.asking`, `copy.privacy.profiles.approved`, `copy.privacy.profiles.approve`, `copy.privacy.profiles.ignore`, `copy.privacy.profiles.rename`, `copy.privacy.profiles.revoke` | inline | privacy/PairingList.tsx, privacy/PairingRow.tsx | `privacy.partial.pairing-rows` |
| Privacy | partial · Revoke with consequence | modal | `copy.privacy.profiles.revokeModal.title`, `copy.privacy.profiles.revokeModal.body`, `copy.privacy.profiles.revokeModal.confirm`, `copy.privacy.profiles.revokeModal.cancel` | modal | privacy/PairingList.tsx | `privacy.partial.revoke-modal` |
| Privacy | error · helper not connected | helper strip | `copy.privacy.helper.notConnected`, `copy.privacy.helper.install` | inline | privacy/HelperStrip.tsx | `privacy.error.not-connected` |
| Privacy | error · pairing failed | helper strip (the help line replaces a Re-pair button: pairing is reset in the extension) | `copy.privacy.helper.pairingFailed`, `copy.privacy.helper.pairingFailedHelp` | inline | privacy/HelperStrip.tsx | `privacy.error.pairing-failed` |
| Privacy | success · Approve | toast | `copy.privacy.profiles.approvedToast` | toast | privacy/PairingList.tsx | `privacy.success.approve-toast` |
| Privacy | success · hide | toast | `copy.privacy.hidden.hiddenToast` | toast | privacy/HiddenApps.tsx | `privacy.success.hide-toast` |
| Privacy | success · rule saved | toast | `copy.privacy.rules.saved` | toast | privacy/RulesEditor.tsx | `privacy.success.rule-toast` |
| Costs | first-run | anchor number, chart and table area | `copy.costs.firstRun`, `copy.costs.headline`, `copy.costs.contextFirstRun` | inline | views/Costs.tsx, components/EmptyState.tsx | `costs.first-run` |
| Costs | loading · skeleton bars | chart area | none (skeleton bars, no text) | inline | views/Costs.tsx (Skeleton) | `costs.loading` |
| Costs | partial · cost unknown | under the anchor number | `copy.costs.unknown` | inline | views/Costs.tsx | `costs.partial.unknown` |
| Costs | error · read failed | page | `copy.costs.loadFailed`, `copy.costs.retry` | inline | views/Costs.tsx | `costs.error.load-failed` |
| Costs | error · API key rejected applies globally | status bar | `copy.notices.conditions.api_key.rejected` | status bar | notices/NoticeHost.tsx | `costs.error.api-key-global` |
| Costs | success · chart and table | chart and table | `copy.costs.headline`, `copy.costs.context`, `copy.costs.columns.date`, `copy.costs.columns.cost` | inline | costs/BarChart.tsx, costs/CostTable.tsx | `costs.success` |
| Costs | success · spending cap reached | status bar | `copy.notices.conditions.spending_cap`, `copy.notices.actions.raiseCap` | status bar | notices/NoticeHost.tsx | `costs.success.cap-reached` |
| Calendar | first-week | beside the capacity ring | `copy.calendar.firstWeek`, `copy.calendar.ring.label` | inline | views/Calendar.tsx, calendar/CapacityRing.tsx | `calendar.first-week` |
| Calendar | partial · away gaps | week grid, striped block | `copy.calendar.away` | inline | calendar/WeekGrid.tsx | `calendar.partial.away` |
| Calendar | empty · no project time | project breakdown | `copy.calendar.noProjects` | inline | calendar/ProjectBreakdown.tsx | `calendar.empty.projects` |
| Calendar | success · grid, ring, breakdown | ring, grid and breakdown | `copy.calendar.ring.label`, `copy.calendar.projects` | inline | views/Calendar.tsx | `calendar.success` |
| Calendar | success · overwork notice above the grid | above the grid | `copy.calendar.overwork.week` | inline | views/Calendar.tsx | `calendar.success.overwork` |
| Settings | first-run · OpenRouter key field | Settings, OpenRouter | `copy.settings.openrouter.keyLabel`, `copy.settings.openrouter.saveKey` | inline | settings/OpenRouter.tsx | `settings.first-run.key-field` |
| Settings | first-run · Test key result | Settings, OpenRouter, result line | `copy.settings.openrouter.worksLimit` | inline | settings/OpenRouter.tsx | `settings.first-run.works-limit` |
| Settings | first-run · Test key result | Settings, OpenRouter, result line | `copy.settings.openrouter.worksNoLimit` | inline | settings/OpenRouter.tsx | `settings.first-run.works-no-limit` |
| Settings | first-run · Test key result | Settings, OpenRouter, result line | `copy.settings.openrouter.rejected` | inline | settings/OpenRouter.tsx | `settings.first-run.rejected` |
| Settings | first-run · Test key result | Settings, OpenRouter, result line | `copy.settings.openrouter.unreachable`, `copy.settings.openrouter.retry` | inline | settings/OpenRouter.tsx | `settings.first-run.unreachable` |
| Settings | error · per-browser helper rows | Settings, Browser helper | `copy.settings.helper.install`, `copy.settings.helper.reinstall`, `copy.settings.helper.missing`, `copy.settings.helper.outdated` | inline | settings/BrowserHelper.tsx | `settings.error.browser-rows` |
| Settings | error · no supported browser | Settings, Browser helper | `copy.settings.helper.none` | inline | settings/BrowserHelper.tsx | `settings.error.no-browser` |
| Settings | error · OpenRouter read failed | Settings, OpenRouter | `copy.settings.openrouter.loadFailed`, `copy.settings.openrouter.reload` | inline | settings/OpenRouter.tsx | `settings.error.openrouter-load` |
| Settings | error · capture read failed | Settings, Capture | `copy.settings.capture.loadFailed`, `copy.settings.capture.reload` | inline | settings/Capture.tsx | `settings.error.capture-load` |
| Settings | error · capture value out of bounds | Settings, Capture, under the field | `copy.settings.capture.errors.scale` | inline | settings/Capture.tsx | `settings.error.capture-bounds` |
| Settings | partial · idle threshold needs the extension | Settings, Capture | `copy.settings.capture.needsExtension` | inline | settings/Capture.tsx | `settings.partial.idle-needs-extension` |

Not built in S6b, by decision: Settings diagnostics (counters, last errors, the export bundle) and the audit lines belong to S7; the optional OpenRouter balance line on Costs is out of scope; the in-memory event buffer of the disk-full row was dropped (events write to SQLite; a failed write pauses capture as `disk_full`). Pairing failed offers help text (`copy.privacy.helper.pairingFailedHelp`) rather than a Re-pair button because a profile's pairing is reset in the browser extension, not in the app; the status-bar "Re-pair" action (`copy.notices.actions.repair`) belongs to the extension's own pairing condition.

## Accessibility notes

Pinned by `apps/desktop/src/a11y.test.tsx`; the Orca pass on the Live Workspace is step by step in `docs/probes/desktop-manual.md` (S6b section).

- **Focus ring token.** `.wl-focus:focus-visible` in `apps/desktop/src/styles/theme.css`: 2 px solid `--color-accent`, offset 2 px, keyboard only. Every button, link, input, select and textarea in the Live Workspace (first-run, recording, reviewing with the editor open), Privacy, Costs, Calendar, the Settings sheet and the modals carries it; the test lists any that do not by name.
- **Roles.** Status bar `role="status"`; modal `role="dialog"` with `aria-modal` and an accessible name from its title; segmented controls `role="radiogroup"` with one `role="radio"` in the tab order and Arrow, Home and End moving the selection; the circular checkboxes (Merge Day sessions, the rule's regex option) `role="checkbox"` with `aria-checked` and Space to toggle; the feed a labelled region holding a `role="list"`, a folded row's accessible name `copy.feed.foldedLabel`. The first-run checklist steps are read-only status, so they are list items that announce `copy.live.setup.done` or `copy.live.setup.todo` as text, not checkboxes (a checkbox that cannot be toggled would mislead a screen reader).
- **Live regions.** Status bar, toast region, the evidence line under the status pill and the batch progress line are `aria-live="polite"`. Nothing is assertive.
- **Tab order.** Header, then navigation, then the page in the information-architecture rank: recording layout session card, offline task, feed, studio rail; reviewing layout studio, session card, timeline strip. DOM order matches the visual order, so no `tabindex` above 0 is used.
- **Contrast pairs.** `apps/desktop/src/styles/theme.pairs.json` lists every text and non-text colour pair with its role; `theme.test.ts` asserts at least 4.5:1 for text and 3:1 for non-text, and gives each exemption (placeholder, hairline, marigold fill) a written reason.
- **Motion.** The recording pulse stops under `prefers-reduced-motion` and while the window is hidden; the draft reveal becomes a fade. Neither carries information the text does not.
