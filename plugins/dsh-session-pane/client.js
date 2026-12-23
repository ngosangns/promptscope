window.__ModuleLoader__.load({
  id: '@local/dsh-session-pane',
  factory(require) {
    const React = require('react')
    const h = React.createElement
    const NUMBER = new Intl.NumberFormat('en')

    function count(value) {
      if (typeof value !== 'number' || !Number.isFinite(value)) return null
      return NUMBER.format(Math.round(value))
    }

    function duration(ms) {
      if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null
      if (ms < 1000) return `${Math.round(ms)} ms`
      const seconds = ms / 1000
      // Round before splitting, so neither form can print 60 seconds.
      if (seconds < 59.95) return `${seconds.toFixed(1)} s`
      const whole = Math.round(seconds)
      return `${Math.floor(whole / 60)} min ${whole % 60} s`
    }

    function occupancy(pressure) {
      if (pressure == null || typeof pressure !== 'object') return null
      const used = pressure.projectedTokens ?? pressure.pressureTokens
      const windowSize = pressure.contextWindow
      if (typeof used !== 'number' || typeof windowSize !== 'number' || windowSize <= 0) return null
      return {
        percent: Math.min(100, Math.round((used / windowSize) * 100)),
        used,
        window: windowSize,
      }
    }

    function text(value) {
      return typeof value === 'string' && value.trim() !== '' ? value.trim() : null
    }

    function sessionView(input) {
      const turns = Array.isArray(input.turns)
        ? input.turns.flatMap((entry) => {
          if (entry == null || typeof entry !== 'object' || typeof entry.turn !== 'number') return []
          return [{ turn: entry.turn, prompt: text(entry.prompt), response: text(entry.response) }]
        })
        : []
      return {
        sessionId: typeof input.sessionId === 'string' ? input.sessionId : '',
        title: text(input.title),
        occupancy: occupancy(input.pressure),
        usage: input.usage && typeof input.usage === 'object' ? input.usage : null,
        breakdown: input.breakdown && typeof input.breakdown === 'object' ? input.breakdown : null,
        stats: input.stats && typeof input.stats === 'object' ? input.stats : null,
        turns,
      }
    }

    const CSS = `
.dsh-session-pane{box-sizing:border-box;height:100%;overflow:auto;padding:16px;color:var(--dsw-alias-label-primary);background:var(--dsw-specific-sidebar-fill,var(--dsw-alias-bg-base));font-size:13px;line-height:1.4}
.dsh-session-pane h2{margin:0 0 4px;font-size:15px;font-weight:600}
.dsh-session-pane .dsh-session-pane-id{margin:0 0 16px;color:var(--dsw-alias-label-secondary);font-size:12px;word-break:break-all}
.dsh-session-pane section{margin:0 0 16px}
.dsh-session-pane h3{margin:0 0 8px;color:var(--dsw-alias-label-secondary);font-size:12px;font-weight:600}
.dsh-session-pane dl{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:4px 12px;margin:0}
.dsh-session-pane dt{color:var(--dsw-alias-label-secondary)}
.dsh-session-pane dd{margin:0;font-variant-numeric:tabular-nums;text-align:right}
.dsh-session-pane .dsh-session-pane-meter{height:6px;margin:0 0 8px;border-radius:3px;background:var(--dsw-alias-border-l1);overflow:hidden}
.dsh-session-pane .dsh-session-pane-meter span{display:block;height:100%;background:var(--dsw-alias-brand-primary)}
.dsh-session-pane .dsh-session-pane-missing,.dsh-session-pane .dsh-session-pane-turn p{margin:0;color:var(--dsw-alias-label-secondary)}
.dsh-session-pane ol{list-style:none;margin:0;padding:0}
.dsh-session-pane li{margin:0 0 10px;padding-bottom:10px;border-bottom:1px solid var(--dsw-alias-border-l1)}
.dsh-session-pane .dsh-session-pane-turn strong{display:block;margin-bottom:4px}
`

    function SessionIcon() {
      return h('svg', { viewBox: '0 0 64 64', width: 28, height: 28, 'aria-hidden': true },
        h('rect', { x: 6, y: 10, width: 34, height: 44, rx: 6, fill: 'currentColor', opacity: 0.35 }),
        h('rect', { x: 44, y: 10, width: 14, height: 44, rx: 4, fill: 'currentColor' }))
    }

    function metricRows(t, pairs) {
      const visible = pairs.filter((pair) => pair.value !== null)
      if (visible.length === 0) return h('p', { className: 'dsh-session-pane-missing' }, t('missing'))
      return h('dl', null, visible.flatMap((pair) => [
        h('dt', { key: `${pair.key}-label` }, t(`rows.${pair.key}`)),
        h('dd', { key: `${pair.key}-value` }, pair.value),
      ]))
    }

    function Section(props) {
      return h('section', null, h('h3', null, props.title), props.children)
    }

    function SessionPane({ sessionId, useProjection, useSessions, t }) {
      const title = useSessions((sessions) => sessions.byId?.[sessionId]?.title)
      const view = sessionView({
        sessionId,
        title,
        usage: useProjection('tokenUsage'),
        pressure: useProjection('contextPressure'),
        breakdown: useProjection('contextBreakdown'),
        turns: useProjection('turnOutline'),
        stats: useProjection('sessionStats'),
      })
      const context = view.occupancy
      return h('div', { className: 'dsh-session-pane', 'data-session-id': view.sessionId },
        h('style', null, CSS),
        h('h2', null, view.title ?? t('emptyTitle')),
        h('p', { className: 'dsh-session-pane-id' }, view.sessionId),
        h(Section, { title: t('sections.context') },
          context === null
            ? h('p', { className: 'dsh-session-pane-missing' }, t('missing'))
            : h('div', null,
              h('div', {
                className: 'dsh-session-pane-meter',
                role: 'meter',
                'aria-valuemin': 0,
                'aria-valuemax': 100,
                'aria-valuenow': context.percent,
                'aria-label': `${context.percent}%`,
              }, h('span', { style: { width: `${context.percent}%` } })),
              metricRows(t, [
                { key: 'used', value: `${count(context.used)} (${context.percent}%)` },
                { key: 'window', value: count(context.window) },
              ]))),
        h(Section, { title: t('sections.tokens') }, metricRows(t, [
          { key: 'input', value: count(view.usage?.uncachedInputTokens) },
          { key: 'output', value: count(view.usage?.outputTokens) },
          { key: 'cacheRead', value: count(view.usage?.cacheReadTokens) },
          { key: 'cacheWrite', value: count(view.usage?.cacheWriteTokens) },
        ])),
        h(Section, { title: t('sections.breakdown') }, metricRows(t, [
          { key: 'system', value: count(view.breakdown?.systemTokens) },
          { key: 'tools', value: count(view.breakdown?.toolsTokens) },
          { key: 'messages', value: count(view.breakdown?.messageTokens) },
        ])),
        h(Section, { title: t('sections.activity') }, metricRows(t, [
          { key: 'turns', value: count(view.stats?.turns) },
          { key: 'steps', value: count(view.stats?.steps) },
          { key: 'model', value: duration(view.stats?.llmMs) },
          { key: 'toolTime', value: duration(view.stats?.toolMs) },
        ])),
        h(Section, { title: t('sections.turns') },
          view.turns.length === 0
            ? h('p', { className: 'dsh-session-pane-missing' }, t('noTurns'))
            : h('ol', null, view.turns.map((turn) => h('li', { key: turn.turn, className: 'dsh-session-pane-turn' },
              h('strong', null, String(turn.turn)),
              turn.prompt ? h('p', null, `${t('turnPrompt')}: ${turn.prompt}`) : null,
              turn.response ? h('p', null, `${t('turnReply')}: ${turn.response}`) : null)))))
    }

    function SessionTitle({ t }) {
      return h('span', null, t('tab.title'))
    }

    const TAB_ID = '@local/dsh-session-pane/session'
    const NS = 'dsh-session-pane'
    return {
      inject: ['slots', 'locale'],
      apply(ctx) {
        const t = ctx.locale.bind(NS)
        const en = {
          'tab.title': 'Session',
          'guide.title': 'Session',
          'guide.description': 'Context, tokens, and turns for this session.',
          emptyTitle: 'Untitled session',
          'sections.context': 'Context',
          'sections.tokens': 'Tokens',
          'sections.breakdown': 'Prompt composition',
          'sections.activity': 'Activity',
          'sections.turns': 'Turns',
          'rows.used': 'Used',
          'rows.window': 'Window',
          'rows.input': 'Input',
          'rows.output': 'Output',
          'rows.cacheRead': 'Cache read',
          'rows.cacheWrite': 'Cache write',
          'rows.system': 'System',
          'rows.tools': 'Tools',
          'rows.messages': 'Messages',
          'rows.turns': 'Turns',
          'rows.steps': 'Steps',
          'rows.model': 'Model time',
          'rows.toolTime': 'Tool time',
          missing: 'Not recorded for this session yet.',
          noTurns: 'No turns yet.',
          turnPrompt: 'Prompt',
          turnReply: 'Reply',
        }
        const vi = {
          'tab.title': 'Phiên',
          'guide.title': 'Phiên',
          'guide.description': 'Ngữ cảnh, token và lượt của phiên này.',
          emptyTitle: 'Phiên chưa có tên',
          'sections.context': 'Ngữ cảnh',
          'sections.tokens': 'Token',
          'sections.breakdown': 'Thành phần prompt',
          'sections.activity': 'Hoạt động',
          'sections.turns': 'Lượt',
          'rows.used': 'Đã dùng',
          'rows.window': 'Cửa sổ',
          'rows.input': 'Đầu vào',
          'rows.output': 'Đầu ra',
          'rows.cacheRead': 'Đọc bộ nhớ đệm',
          'rows.cacheWrite': 'Ghi bộ nhớ đệm',
          'rows.system': 'Hệ thống',
          'rows.tools': 'Công cụ',
          'rows.messages': 'Tin nhắn',
          'rows.turns': 'Lượt',
          'rows.steps': 'Bước',
          'rows.model': 'Thời gian mô hình',
          'rows.toolTime': 'Thời gian công cụ',
          missing: 'Phiên này chưa ghi dữ liệu này.',
          noTurns: 'Chưa có lượt nào.',
          turnPrompt: 'Câu hỏi',
          turnReply: 'Trả lời',
        }
        ctx.effect(() => ctx.locale.register(NS, { en, vi }), 'dsh-session-pane: locale')
        ctx.inject(['sidebarRightTabs'], (scoped) => {
          const tabs = scoped.sidebarRightTabs
          scoped.effect(() => tabs.register({
            id: TAB_ID,
            kind: 'sessionPane',
            priority: 'extension',
            title: () => t('tab.title'),
            guide: [{
              id: 'session',
              order: 40,
              title: () => t('guide.title'),
              description: () => t('guide.description'),
              icon: SessionIcon,
            }],
          }), 'dsh-session-pane: tab type')
        })
        ctx.effect(() => ctx.slots.inject('sidebar.right.pane.tab', () => ctx.slots.register({
          name: 'sidebar.right.pane.tab',
          key: TAB_ID,
          locale: NS,
        }, SessionPane)), 'dsh-session-pane: tab body')
        ctx.effect(() => ctx.slots.inject('sidebar.right.pane.tab.title', () => ctx.slots.register({
          name: 'sidebar.right.pane.tab.title',
          key: TAB_ID,
          locale: NS,
        }, SessionTitle)), 'dsh-session-pane: tab title')
      },
    }
  },
})
