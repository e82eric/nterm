import type { Register } from 'claude-code'

// What a fork is told first. The system prompt of a resumed session is the
// one recorded with it, so this goes as its first prompt, not there.
const FORKED =
  'This session is a fork of Claude Code session {id}, opened in an nterm pane beside it. ' +
  'The original carries on separately, and nothing done here reaches it. ' +
  'Do not start or continue any work now: reply with one short line saying this is a fork, ' +
  'then wait for what I ask next.'
const MID_TURN =
  ' It was forked while the original was in the middle of a turn, so the conversation above ' +
  'may end partway through a task or a tool call. That work is the original session\'s, ' +
  'which is still doing it: do not continue it, finish it or run any of it again here.'

export const register: Register = on => {
  // Whether the main conversation is in the middle of a turn. The
  // session's own state reads busy while a command runs, so it cannot say.
  let isMidTurn = false
  on('turn.start', ($, e, next) => {
    if (e.agentId === undefined) isMidTurn = true

    return next(e)
  })
  on('turn.complete', ($, e, next) => {
    if (e.agentId === undefined) isMidTurn = false

    return next(e)
  })

  on('session.start', async ($, e, next) => {
    await $.command.register({
      name: 'sid',
      description: "Show this session's id",
      // Answers while a turn is running too.
      immediate: true,
    })
    await $.command.register({
      name: 'fork-pane',
      description: 'Fork this session into an nterm pane beside this one',
      argumentHint: '[float]',
      immediate: true,
    })

    return next(e)
  })

  on('command.run', { command: 'sid' }, async $ => {
    const id = await $.session.id()
    // The command's own line is drawn only once the turn has ended: this
    // shows at once.
    $.ui.toast(id, { timeoutMs: 10000 })

    return { text: id, isTextDisplayOnly: true }
  })

  // The fork is another Claude Code, started by the nterm daemon that runs
  // this pane's shell: see `nterm-daemon split`.
  on('command.run', { command: 'fork-pane' }, async ($, e) => {
    const said = (text: string) => {
      $.ui.toast(text, { timeoutMs: 8000 })

      return { text, isTextDisplayOnly: true as const }
    }
    const daemon = await $.env.get('NTERM_DAEMON_PROGRAM')
    if (!daemon || !(await $.env.get('NTERM_PANE'))) {
      return said('Not forked: this session is not in an nterm pane.')
    }
    const where = e.args.trim()
    if (where !== '' && where !== 'float') {
      return said('Not forked: /fork-pane takes nothing, or "float".')
    }
    const id = await $.session.id()
    const claude = (await $.env.get('CLAUDE_CODE_EXECPATH')) || 'claude'
    const told = FORKED.replace('{id}', id) + (isMidTurn ? MID_TURN : '')
    const ran = await $.process.run([
      daemon,
      'split',
      where === 'float' ? '--float' : '--focus',
      '--cwd',
      await $.session.cwd(),
      '--',
      claude,
      '--resume',
      id,
      '--fork-session',
      told,
    ])
    if (ran.exitCode !== 0) {
      return said(`Not forked: ${(ran.stderr || ran.stdout).trim() || `exit ${ran.exitCode}`}`)
    }

    return said(`Forked into pane ${ran.stdout.trim()}${isMidTurn ? ', mid-turn' : ''}.`)
  })
}
