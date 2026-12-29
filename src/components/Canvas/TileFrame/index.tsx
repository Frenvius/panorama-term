import { isRemote } from '~/adapter/transport';
import React from 'react';
import { X, Pin, Bell, Play, BellOff, Power, History, Minus, Square, Link2, PinOff, Copy, Focus, Pencil, Hammer, Trash2, ArrowUp, Loader2, Maximize, Minimize, RotateCw, CopyPlus, ArrowDown, Link2Off, GitBranch, ShieldCheck, SquareTerminal, SquareKanban, ChevronDown, FolderOpen, ClipboardCopy, ClipboardPaste, ArrowLeftRight, FoldHorizontal } from 'lucide-react';

import type { Tile, View } from '~/domain/interfaces/canvas.interface';
import type { RunPhase } from '~/domain/interfaces/run.interface';
import type { IdeInfo } from '~/adapter/shell/shell.client';
import type { ContextMenuEntry } from '~/components/commons/ContextMenu';
import { useTileHost } from '~/usecase/context/TileHostContext';
import type { TileStatus, TileLink } from '~/usecase/context/TileHostContext';
import NoteTile from '~/components/Canvas/NoteTile';
import OrchBoard from '~/components/Canvas/OrchBoard';
import NoteTabs from '~/components/Canvas/NoteTabs';
import EditorTile from '~/components/Canvas/EditorTile';
import ChatTile from '~/components/Canvas/ChatTile';
import DiffViewer from '~/components/DiffViewer';
import { noteTheme } from '~/usecase/util/note';
import { parseFrontTitle, parseFrontField, setFrontField, withBody } from '~/usecase/util/noteMeta';
import { joinTabs, nameTabs, noteTabs } from '~/usecase/util/noteTabs';
import type { NoteTab } from '~/usecase/util/noteTabs';
import type { NoteTabActions } from '~/components/Canvas/NoteTabs';
import { writeNote } from '~/adapter/notes/notes.client';
import AgentLogo from '~/components/commons/AgentLogo';
import type { AgentType } from '~/components/Terminal/AgentBar/parse';
import ContextMenu from '~/components/commons/ContextMenu';
import CrashNotice from '~/components/commons/CrashNotice';
import ErrorBoundary from '~/components/commons/ErrorBoundary';
import BranchMenu from '~/components/Canvas/TileFrame/BranchMenu';
import HistoryMenu from '~/components/Canvas/TileFrame/HistoryMenu';
import ChatHistoryMenu from '~/components/Canvas/ChatTile/HistoryMenu';
import type { ChatTileControls } from '~/components/Canvas/ChatTile/types';
import type { ChatHistoryEntry, ChatSearchHit } from '~/domain/interfaces/chatSession.interface';
import { hasHistory, resumeCommand } from '~/usecase/util/agentHistory';
import { reportAgent } from '~/usecase/util/tileActivity';
import { useTileRestart } from '~/usecase/util/tileRestart';
import type { TerminalRestart } from '~/domain/interfaces/pty.interface';
import GridTerminal from '~/components/Terminal/GridTerminal';
import DormantTerminal from '~/components/Terminal/DormantTerminal';
import { canSleep } from '~/usecase/util/dormant';
import TasksTile from '~/components/Canvas/TasksTile';
import { useRun } from '~/usecase/hooks/useRun';
import { stopRun } from '~/adapter/run/run.client';
import { writeClipboard } from '~/adapter/clipboard/clipboard.client';
import { cachedIdes, detectIdes } from '~/adapter/shell/shell.client';
import { useBranches } from '~/usecase/hooks/useBranches';
import { notifyClaude } from '~/components/commons/Notifications/bridge';
import { useRepoState } from '~/usecase/hooks/useRepoState';
import { useTermCellWidth } from '~/usecase/hooks/useTermCellWidth';
import { operationTag } from '~/usecase/util/repoOperation';
import { useChatWide } from '~/usecase/util/chatWidth';
import { useHeaderParts } from '~/usecase/hooks/useHeaderParts';
import { tileLabel, stripSpinner, stripStarPrefix, hasSpinnerPrefix } from '~/usecase/util/title';
import { ideMenuItem } from '~/components/commons/ContextMenu/ideItem';
import { boardSubmenu } from '~/components/commons/ContextMenu/boardSubmenu';
import { TILE_GAP } from '~/usecase/util/constants';
import { termGridOf } from '~/usecase/util/termGrid';
import { getBinding, formatCombo } from '~/usecase/util/keybindings';

import styles from './styles.module.scss';

interface TileFrameProps {
  tile: Tile;
  view: View;
  link: TileLink;
  status: TileStatus;
}

const EMBED = { embedded: true };

const HANDLES = ['n', 's', 'e', 'w', 'nw', 'ne', 'sw', 'se'];

const DRAG_THRESHOLD = 4;

const RUN_ICON = 14;

const PHASE_LABEL: Record<RunPhase, string> = { starting: 'Starting', restarting: 'Restarting', stopping: 'Stopping', killing: 'Killing' };

const commitCount = (n: number): string => (n > 99 ? '99+' : String(n));

const tileCrash = (retry: () => void) => <CrashNotice title="This tile hit an error" action="Reload tile" onAction={retry} />;

const FS_HEADER_EXTRA = 8;

const TileFrame = ({ tile, view, status, link }: TileFrameProps) => {
  const { actions, spaces, activeSpaceId, fsBox, exiting, boards } = useTileHost();
  const { live, active, hidden, visible, selected, fullscreen, alert } = status;
  const { active: linkActive, target: linkTarget, linkedTerms } = link;
  const unlink = tile.type === 'term'
    ? actions.unlinkTerm
    : tile.type === 'chat'
      ? (tileId: string, noteId: string) => actions.unlinkNote(noteId, tileId)
      : actions.unlinkNote;
  const {
    onSnap, onClose, onReveal, onLink, onCwd, onMove, onRename, onResize, onActivate,
    onSleep, onWake, onCopyNote, onCopyPath, onPasteNote, onNoteTitle, onOscTitle, onDuplicate, onFocusTile,
    onTogglePin, onToggleRaw, onMoveToSpace, onPatchOrchTile, onPatchChatTile, onNoteChange, onNoteEditor,
    onAgentState, onLinkDragStart, onOpenRunOutput, onToggleSelect, onToggleFullscreen, onToggleNotifyMute,
    onCopyNoteSelection
  } = actions;
  const k = view.k;
  const parts = useHeaderParts();
  const cellW = useTermCellWidth();
  const drag = React.useRef<{ sx: number; sy: number; ox: number; oy: number; pid: number; on: boolean } | null>(null);
  const resize = React.useRef<{ x: number; y: number; dir: string } | null>(null);
  const [agentType, setAgentType] = React.useState<AgentType | null>(null);
  const [agentBusy, setAgentBusy] = React.useState(false);
  const [progress, setProgress] = React.useState<{ state: number; pct: number } | null>(null);
  const [diff, setDiff] = React.useState<{ a: number; r: number } | null>(null);
  const onClaudeStatus = (s: string) => setAgentBusy(s === 'busy');
  const agentLive = agentType !== null;
  React.useEffect(() => {
    if (live && tile.type === 'term') onAgentState(tile.id, agentLive, agentBusy);
  }, [tile.id, tile.type, live, agentLive, agentBusy, onAgentState]);
  React.useEffect(() => reportAgent(tile.id, agentType, agentBusy), [tile.id, agentType, agentBusy]);
  const onClaudeDiff = (a: number, r: number) => setDiff(a || r ? { a, r } : null);
  const onProgress = (state: number, pct: number) => setProgress(state === 0 || state === 3 ? null : { state, pct });

  const startDrag = (e: React.PointerEvent) => {
    if (e.button !== 0 || fullscreen) return;
    e.stopPropagation();
    if (e.shiftKey) {
      onToggleSelect(tile.id);
      return;
    }
    if (!selected) onActivate(tile.id);
    if (tile.pinned) return;
    if ((e.target as Element).closest('button, input')) return;
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    drag.current = { sx: e.clientX, sy: e.clientY, ox: tile.x, oy: tile.y, pid: e.pointerId, on: false };
  };
  const onDrag = (e: React.PointerEvent) => {
    const d = drag.current;
    if (!d) return;
    if (!d.on) {
      if (Math.abs(e.clientX - d.sx) < DRAG_THRESHOLD && Math.abs(e.clientY - d.sy) < DRAG_THRESHOLD) return;
      d.on = true;
    }
    onMove(tile.id, d.ox + (e.clientX - d.sx) / k, d.oy + (e.clientY - d.sy) / k);
  };
  const endDrag = () => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    if (d.on) onSnap(tile.id);
  };

  const startResize = (dir: string) => (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    onActivate(tile.id);
    (e.target as Element).setPointerCapture(e.pointerId);
    resize.current = { x: e.clientX, y: e.clientY, dir };
  };
  const onResizeMove = (e: React.PointerEvent) => {
    const r = resize.current;
    if (!r) return;
    onResize(tile.id, r.dir, e.clientX - r.x, e.clientY - r.y);
    resize.current = { ...r, x: e.clientX, y: e.clientY };
  };
  const endResize = () => {
    if (!resize.current) return;
    resize.current = null;
    onSnap(tile.id);
  };

  const [restart, setRestart] = React.useState<TerminalRestart>({ key: 0 });
  const [restarting, setRestarting] = React.useState(false);
  const [elevated, setElevated] = React.useState(false);
  const restartWith = (command?: string) => {
    setRestart((r) => ({ key: r.key + 1, command }));
    setRestarting(true);
  };
  const chat = tile.type === 'chat';
  const chatControls = React.useRef<ChatTileControls | null>(null);
  const restartTile = () => {
    if (chat) chatControls.current?.newChat();
    else restartWith();
  };
  useTileRestart(tile.id, restartWith);

  React.useEffect(() => {
    if (!restarting) return;
    const t = setTimeout(() => setRestarting(false), 700);
    return () => clearTimeout(t);
  }, [restarting, restart]);

  const toggleElevated = () => {
    setElevated((v) => !v);
    setRestart((r) => ({ key: r.key + 1 }));
  };
  const closeTile = () => onClose(tile.id);
  const sleepThisTile = () => onSleep(tile.id);
  const wakeThisTile = () => onWake(tile.id);
  const focusTile = () => onFocusTile(tile.id, true);
  const toggleFullscreen = () => onToggleFullscreen(tile.id);
  const oscTitle = tile.oscTitle ? stripStarPrefix(tile.oscTitle).trim() : '';
  const spinning = !tile.userTitle && agentBusy && hasSpinnerPrefix(oscTitle);
  const headerAgent = chat ? tile.chatProvider ?? tile.chatResumeProvider : agentType && !spinning ? agentType : undefined;
  const label = tile.runCwd
    ? tile.userTitle || tile.autoTitle || 'run'
    : tile.type === 'orch' || tile.type === 'tasks'
    ? tileLabel(tile)
    : tile.userTitle
      || (agentType && oscTitle && (spinning ? oscTitle : stripSpinner(oscTitle)))
      || (tile.type === 'editor' ? tile.autoTitle : tile.cwd)
      || tile.autoTitle
      || `${tile.type} · ${tile.id}`;
  const folder = tile.cwd && label !== tile.cwd ? tile.cwd.replace(/[\\/]+$/, '').split(/[\\/]/).pop() : '';

  const note = tile.type === 'note';
  const code = tile.type === 'code';
  const editor = tile.type === 'editor';
  const runView = Boolean(tile.runCwd);
  const runHost = tile.type === 'term' || chat;
  const runCwd = runHost ? tile.runCwd ?? tile.cwd : undefined;
  const runTile = runHost ? (runView ? tile.ptySessionId?.replace(/^(run|build):/, '') : tile.id) : undefined;
  const viewKind = runView && tile.ptySessionId?.startsWith('build:') ? ('build' as const) : ('run' as const);
  const run = useRun(runCwd, runTile, viewKind);
  const build = useRun(runView ? undefined : runCwd, runView ? undefined : tile.id, 'build');
  const running = run.status.state === 'running';
  const runFailed = run.status.state === 'exited' && (run.status.exitCode ?? 0) !== 0 && !run.status.stoppedByUser;
  const building = build.status.state === 'running';
  const buildOk = build.status.state === 'exited' && (build.status.exitCode ?? 0) === 0;
  const buildFailed = build.status.state === 'exited' && (build.status.exitCode ?? 0) !== 0 && !build.status.stoppedByUser;
  const showRunBtn = parts.run && runHost && !runView && Boolean(tile.cwd) && (run.commands.length > 0 || run.status.state !== 'none');
  const showBuildBtn = parts.build && runHost && !runView && Boolean(tile.cwd) && (build.commands.length > 0 || build.status.state !== 'none');
  const [runMenu, setRunMenu] = React.useState<{ x: number; y: number } | null>(null);
  const [buildMenu, setBuildMenu] = React.useState<{ x: number; y: number } | null>(null);
  const [killMenu, setKillMenu] = React.useState<{ x: number; y: number } | null>(null);
  const closeRunMenu = () => setRunMenu(null);
  const closeBuildMenu = () => setBuildMenu(null);
  const closeKillMenu = () => setKillMenu(null);
  const [historyMenu, setHistoryMenu] = React.useState<{ x: number; y: number } | null>(null);
  const historyAgent = hasHistory(agentType) && tile.cwd ? agentType : null;
  const hasHistoryButton = Boolean(historyAgent) || (chat && Boolean(tile.cwd));
  const resumeChat = (entry: ChatHistoryEntry) => {
    setHistoryMenu(null);
    chatControls.current?.resume(entry);
  };
  const chatWide = useChatWide(tile.chatWide);
  const toggleChatWide = () => onPatchChatTile(tile.id, { chatWide: !chatWide });
  const openChatHit = (hit: ChatSearchHit) => {
    setHistoryMenu(null);
    chatControls.current?.openSession(hit.sessionId, hit.seq);
  };
  const closeHistory = () => setHistoryMenu(null);
  const openHistory = (e: React.MouseEvent) => {
    e.stopPropagation();
    setHistoryMenu(menuAtButton(e));
  };
  const resumeConversation = (id: string) => {
    const command = historyAgent && resumeCommand(historyAgent, id);
    if (command) restartWith(command);
  };
  const runBusy = running || run.phase !== null;
  const buildBusy = building || build.phase !== null;
  const runKillable = run.phase === 'stopping' || run.phase === 'killing';
  const runCmd = run.status.cmd ?? run.defaultCmd;
  const buildCmd = build.status.cmd ?? build.defaultCmd;
  const runLine = run.lastLine ? ` - ${run.lastLine}` : '';
  const runTip = run.phase
    ? `${PHASE_LABEL[run.phase]} '${runCmd}'${runLine}`
    : running
      ? `Rerun '${runCmd}'${runLine}`
      : runFailed
        ? `'${runCmd}' exited with code ${run.status.exitCode}`
        : run.defaultCmd
          ? `Run '${run.defaultCmd}'`
          : 'Run';
  const runBtnClass = runBusy
    ? `${styles.action} ${styles.runBtn} ${styles.busyFill}${run.phase ? ` ${styles.pending}` : ''}`
    : `${styles.action} ${styles.runBtn} ${styles.runIdle}`;
  const buildBtnClass = buildBusy
    ? `${styles.action} ${styles.runBtn} ${styles.busyFill}${build.phase ? ` ${styles.pending}` : ''}`
    : `${styles.action} ${styles.runBtn}`;
  const runIcon =
    run.phase === 'restarting' ? (
      <RotateCw size={RUN_ICON} strokeWidth={2} className={styles.spin} />
    ) : run.phase ? (
      <Loader2 size={RUN_ICON} strokeWidth={2} className={styles.spin} />
    ) : running ? (
      <RotateCw size={RUN_ICON} strokeWidth={2} />
    ) : (
      <Play size={RUN_ICON} strokeWidth={2} />
    );
  const runStopTip = run.phase === 'stopping' ? 'Kill process now' : run.phase === 'killing' ? 'Killing process tree' : `Stop '${runCmd}'`;
  const buildTip = build.phase
    ? `${PHASE_LABEL[build.phase]} '${buildCmd}'`
    : building
      ? `Rebuild '${buildCmd}'`
      : buildFailed
        ? `'${buildCmd}' failed with code ${build.status.exitCode}`
        : buildOk
          ? `'${buildCmd}' finished`
          : build.defaultCmd
            ? `Build '${build.defaultCmd}'`
            : 'Build';

  React.useEffect(() => {
    if (!run.crashed) return;
    run.clearCrashed();
    if (!runView) notifyClaude(tile.id, 'generic', `${run.crashed.cmd ?? 'run'} exited with code ${run.crashed.exitCode ?? '?'}`, 'Run crashed');
  }, [run, runView, tile.id]);

  React.useEffect(() => {
    if (!build.crashed) return;
    build.clearCrashed();
    notifyClaude(tile.id, 'generic', `${build.crashed.cmd ?? 'build'} exited with code ${build.crashed.exitCode ?? '?'}`, 'Build failed');
  }, [build, tile.id]);

  const buildStop = build.stop;
  React.useEffect(() => {
    if (!buildOk) return;
    const t = setTimeout(() => buildStop(), 3000);
    return () => clearTimeout(t);
  }, [buildOk, buildStop]);

  const menuAtButton = (e: React.MouseEvent): { x: number; y: number } => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return { x: r.left, y: r.bottom + 4 };
  };

  const openRunOutput = () => {
    const sid = run.status.sessionId;
    if (sid && tile.cwd) onOpenRunOutput(tile.id, tile.cwd, sid, run.status.cmd ?? run.defaultCmd ?? 'run');
  };

  const onRunClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (running) run.restart();
    else if (run.status.state === 'exited') run.start(run.status.cmd);
    else run.start();
  };

  const onRunCaret = (e: React.MouseEvent) => {
    e.stopPropagation();
    setRunMenu(menuAtButton(e));
  };

  const stopRunning = () => run.stop();
  const stopBuilding = () => build.stop(true);

  const onRunStop = (e: React.MouseEvent) => {
    e.stopPropagation();
    run.stop(runKillable);
  };

  const onBuildClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (building) build.restart();
    else build.start();
  };

  const onBuildStop = (e: React.MouseEvent) => {
    e.stopPropagation();
    stopBuilding();
  };

  const onBuildCaret = (e: React.MouseEvent) => {
    e.stopPropagation();
    setBuildMenu(menuAtButton(e));
  };

  const openBuildOutput = () => {
    const sid = build.status.sessionId;
    if (sid && tile.cwd) onOpenRunOutput(tile.id, tile.cwd, sid, build.status.cmd ?? build.defaultCmd ?? 'build');
  };

  const buildMenuItems: ContextMenuEntry[] = building
    ? [
        { label: 'Open output', icon: <SquareTerminal size={15} strokeWidth={1.75} />, onSelect: openBuildOutput },
        'separator',
        { label: 'Stop build', icon: <X size={15} strokeWidth={1.75} />, danger: true, onSelect: stopBuilding }
      ]
    : [
        ...(build.status.sessionId
          ? ([{ label: 'Open output', icon: <SquareTerminal size={15} strokeWidth={1.75} />, onSelect: openBuildOutput }, 'separator'] as ContextMenuEntry[])
          : []),
        ...build.commands.map((cmd) => ({
          label: cmd === build.defaultCmd ? `${cmd}  (default)` : cmd,
          icon: <Hammer size={15} strokeWidth={1.75} />,
          onSelect: () => build.start(cmd)
        }))
      ];

  const onRunViewClose = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (running) setKillMenu(menuAtButton(e));
    else onClose(tile.id);
  };

  const killRun = () => {
    if (runTile) void stopRun(runTile, true, viewKind);
    onClose(tile.id);
  };

  const runMenuItems: ContextMenuEntry[] =
    run.status.state === 'none'
      ? run.commands.map((cmd) => ({
          label: cmd === run.defaultCmd ? `${cmd}  (default)` : cmd,
          icon: <Play size={15} strokeWidth={1.75} />,
          onSelect: () => run.start(cmd)
        }))
      : running
        ? [
            { label: 'Open output', icon: <SquareTerminal size={15} strokeWidth={1.75} />, onSelect: openRunOutput },
            { label: 'Restart', icon: <RotateCw size={15} strokeWidth={1.75} />, onSelect: run.restart },
            'separator',
            { label: 'Stop', icon: <X size={15} strokeWidth={1.75} />, danger: true, onSelect: stopRunning }
          ]
        : [
            { label: 'Open output', icon: <SquareTerminal size={15} strokeWidth={1.75} />, onSelect: openRunOutput },
            { label: 'Run again', icon: <Play size={15} strokeWidth={1.75} />, onSelect: () => run.start(run.status.cmd) },
            'separator',
            { label: 'Clear status', icon: <X size={15} strokeWidth={1.75} />, onSelect: () => run.stop() }
          ];
  const tint = note ? noteTheme(tile.color) : null;
  const noteTint = tint ? { background: tint.body, color: tint.text } : null;
  const noteTitle = note ? parseFrontTitle(tile.content) : '';
  const noteLabel = note ? noteTitle || 'Note' : null;
  const copyNote = () => onCopyNote(tile.id);
  const copyNoteSelection = () => onCopyNoteSelection(tile.id);
  const pasteNote = () => onPasteNote(tile.id);
  const toggleRaw = () => onToggleRaw(tile.id);
  const stopDrag = (e: React.PointerEvent) => e.stopPropagation();
  const startLinkDrag = (e: React.PointerEvent) => onLinkDragStart(tile.id, e);

  const sections = note ? noteTabs(tile.content) : [];
  const activeTabName = note ? parseFrontField(tile.content, 'tab') : '';
  const tab = Math.max(0, sections.findIndex((s) => s.name === activeTabName));

  const saveTabs = (next: NoteTab[], active: number) => {
    const named = nameTabs(next);
    const current = named.length > 1 ? named[active].name : '';
    const full = setFrontField(withBody(tile.content || '', joinTabs(named)), 'tab', current);
    onNoteChange(tile.id, full);
    void writeNote(tile.id, full).catch(() => {});
  };

  const tabActions: NoteTabActions = {
    select: (i) => {
      onActivate(tile.id);
      if (i !== tab) saveTabs(sections, i);
    },
    add: () => saveTabs([...sections, { name: '', text: '' }], sections.length),
    rename: (i, name) => {
      if (sections.some((s, j) => j !== i && s.name === name)) return;
      saveTabs(sections.map((s, j) => (j === i ? { ...s, name } : s)), tab);
    },
    close: (i) => {
      const rest = sections.filter((_, j) => j !== i);
      const next = i < tab ? tab - 1 : Math.min(tab, rest.length - 1);
      saveTabs(rest.length === 1 ? [{ name: '', text: rest[0].text }] : rest, next);
    }
  };

  const [menu, setMenu] = React.useState<{ x: number; y: number } | null>(null);
  const [menuInContent, setMenuInContent] = React.useState(false);
  const [ides, setIdes] = React.useState<IdeInfo[]>(cachedIdes);
  const [idesLoading, setIdesLoading] = React.useState(false);
  const [renaming, setRenaming] = React.useState(false);
  const [draft, setDraft] = React.useState('');
  const renameRef = React.useRef<HTMLInputElement>(null);

  const closeMenu = () => setMenu(null);
  const openMenu = (e: React.MouseEvent, inContent = false) => {
    if (fullscreen) return;
    e.preventDefault();
    e.stopPropagation();
    onActivate(tile.id);
    setMenuInContent(inContent);
    setMenu({ x: e.clientX, y: e.clientY });
    const cwd = tile.cwd;
    if (runHost && cwd) {
      if (!ides.length) setIdesLoading(true);
      void detectIdes(cwd).then((list) => {
        setIdes(list);
        setIdesLoading(false);
      });
    }
  };

  const startRename = () => {
    setDraft(note ? noteTitle : tile.userTitle || tile.autoTitle || '');
    setRenaming(true);
  };
  const startTitleEdit = (e: React.MouseEvent) => {
    e.stopPropagation();
    startRename();
  };
  const commitRename = () => {
    if (!renaming) return;
    setRenaming(false);
    const next = draft.trim();
    if (note) {
      if (next !== noteTitle) onNoteTitle(tile.id, next);
      return;
    }
    if (next === (tile.userTitle || '')) return;
    onRename(tile.id, next);
  };
  const onRenameKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter') commitRename();
    if (e.key === 'Escape') setRenaming(false);
  };

  React.useEffect(() => {
    if (renaming) renameRef.current?.select();
  }, [renaming]);

  const togglePin = () => onTogglePin(tile.id);
  const toggleNotifyMute = () => onToggleNotifyMute(tile.id);
  const duplicate = () => onDuplicate(tile.id);
  const copyPath = () => onCopyPath(tile.id);
  const copyTitle = () => writeClipboard(noteLabel ?? stripSpinner(label));
  const reveal = () => onReveal(tile.id);

  const [branchLocal, setBranchLocal] = React.useState<{ x: number; y: number } | null>(null);
  const repo = useRepoState(tile.cwd);
  const branches = useBranches(tile.cwd, branchLocal !== null, repo);
  const repoLabel = repo ? (repo.branch ?? repo.head ?? undefined) : undefined;
  const branchLabel = repo ? repoLabel : tile.branch;

  React.useEffect(() => {
    if (!repo || !tile.cwd || repoLabel === tile.branch) return;
    onCwd(tile.id, tile.cwd, repoLabel);
  }, [repo, repoLabel, tile.id, tile.cwd, tile.branch, onCwd]);

  const closeBranches = () => setBranchLocal(null);

  const openBranches = (e: React.MouseEvent) => {
    e.stopPropagation();
    const btn = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const tileRect = (e.currentTarget as HTMLElement).closest('[data-tile]')?.getBoundingClientRect();
    if (!tileRect) return;
    const scale = fullscreen ? 1 : k;
    setBranchLocal({ x: (btn.left - tileRect.left) / scale, y: (btn.bottom - tileRect.top) / scale + 4 });
  };

  const fullscreenItem: ContextMenuEntry = {
    label: fullscreen ? 'Exit fullscreen' : 'Fullscreen',
    icon: fullscreen ? <Minimize size={15} strokeWidth={1.75} /> : <Maximize size={15} strokeWidth={1.75} />,
    shortcut: formatCombo(getBinding('tile.fullscreen')),
    onSelect: toggleFullscreen
  };
  const pinItem: ContextMenuEntry = {
    label: tile.pinned ? 'Unpin' : 'Pin',
    icon: tile.pinned ? <PinOff size={15} strokeWidth={1.75} /> : <Pin size={15} strokeWidth={1.75} />,
    onSelect: togglePin
  };
  const notifyMuteItem: ContextMenuEntry = {
    label: tile.notifyMuted ? 'Unmute notifications' : 'Mute notifications',
    icon: tile.notifyMuted ? <Bell size={15} strokeWidth={1.75} /> : <BellOff size={15} strokeWidth={1.75} />,
    onSelect: toggleNotifyMute
  };
  const closeItem: ContextMenuEntry = {
    label: 'Close',
    icon: <Trash2 size={15} strokeWidth={1.75} />,
    shortcut: formatCombo(getBinding('tile.close')),
    danger: true,
    onSelect: closeTile
  };

  const ideItem = ideMenuItem({ cwd: tile.cwd, ides, loading: idesLoading, spinClass: styles.spin });

  const noteContentItems: ContextMenuEntry[] = menuInContent
    ? [
        { label: 'Copy', icon: <Copy size={15} strokeWidth={1.75} />, onSelect: copyNoteSelection },
        { label: 'Paste', icon: <ClipboardPaste size={15} strokeWidth={1.75} />, onSelect: pasteNote },
        'separator'
      ]
    : [];

  const linkItems: ContextMenuEntry[] = [
    ...(linkTarget
      ? [
          {
            label: `Link to ${linkTarget.name}`,
            icon: <Link2 size={15} strokeWidth={1.75} />,
            onSelect: () => onLink(tile.id, linkTarget.id)
          }
        ]
      : []),
    ...linkedTerms.map((lt) => ({
      label: `Unlink from ${lt.name}`,
      icon: <Link2Off size={15} strokeWidth={1.75} />,
      onSelect: () => unlink(tile.id, lt.id)
    }))
  ];
  if (linkItems.length) linkItems.push('separator');

  const noteMenuItems: ContextMenuEntry[] = [
    ...noteContentItems,
    { label: 'Rename', icon: <Pencil size={15} strokeWidth={1.75} />, onSelect: startRename },
    { label: 'Duplicate', icon: <CopyPlus size={15} strokeWidth={1.75} />, onSelect: duplicate },
    { label: 'Copy title', icon: <ClipboardCopy size={15} strokeWidth={1.75} />, onSelect: copyTitle },
    pinItem,
    'separator',
    ...linkItems,
    { label: 'Focus', icon: <Focus size={15} strokeWidth={1.75} />, onSelect: focusTile },
    fullscreenItem,
    'separator',
    closeItem
  ];

  const runViewMenuItems: ContextMenuEntry[] = [
    { label: 'Hide output', icon: <Minus size={15} strokeWidth={1.75} />, onSelect: closeTile },
    { label: 'Restart', icon: <RotateCw size={15} strokeWidth={1.75} />, onSelect: run.restart },
    { label: 'Focus', icon: <Focus size={15} strokeWidth={1.75} />, onSelect: focusTile },
    'separator',
    { label: 'Stop and close', icon: <X size={15} strokeWidth={1.75} />, danger: true, onSelect: killRun }
  ];

  const otherSpaces = spaces.filter((t) => t.id !== activeSpaceId);
  if (otherSpaces.length > 0) {
    const moveItem: ContextMenuEntry = {
      label: 'Move to Space',
      icon: <ArrowLeftRight size={15} strokeWidth={1.75} />,
      submenu: otherSpaces.map((t) => ({
        label: t.name,
        onSelect: () => onMoveToSpace(tile.id, t.id)
      }))
    };
    const noteCloseIndex = noteMenuItems.findIndex((item) => typeof item !== 'string' && item.label === 'Close');
    if (noteCloseIndex !== -1) {
      noteMenuItems.splice(noteCloseIndex, 0, moveItem, 'separator');
    }
  }

  const orch = tile.type === 'orch';
  const tasks = tile.type === 'tasks';
  const boardProject = orch ? null : boards.projectOf(tile.id);
  const activeBoards = boardProject ? boards.runsForTile(tile.id) : [];

  const boardSubmenuItems: ContextMenuEntry[] =
    boardProject?.kind === 'project'
      ? boardSubmenu(
          activeBoards,
          (runId) => boards.openBoard(runId, tile.id, boardProject.repo, boardProject.frameId),
          () => boards.newBoard(boardProject.repo, tile.id, boardProject.frameId),
          boardProject.repo
        )
      : boardProject?.kind === 'noFolder'
      ? [...activeBoards.map((s) => ({ label: `${s.run.title} (${s.run.repo.replace(/[\\/]+$/, '').split(/[\\/]/).pop()})`, onSelect: () => boards.openBoard(s.run.id, tile.id, s.run.repo, boardProject.frameId) })), { label: 'Set folder...', onSelect: () => boards.setFolder(boardProject.frameId) }]
      : [];

  const boardMenuItem: ContextMenuEntry | null =
    boardProject === null
      ? null
      : boardProject.kind === 'loose'
      ? activeBoards.length === 0 ? { label: 'Create board...', icon: <SquareKanban size={15} strokeWidth={1.75} />, onSelect: () => boards.createProject(tile.id) } : { label: 'Board', icon: <SquareKanban size={15} strokeWidth={1.75} />, submenu: [...activeBoards.map((s) => ({ label: `Open board: ${s.run.title}`, onSelect: () => boards.openBoard(s.run.id, tile.id, s.run.repo) })), { label: 'Create board...', onSelect: () => boards.createProject(tile.id) }] }
      : { label: 'Board', icon: <SquareKanban size={15} strokeWidth={1.75} />, submenu: boardSubmenuItems };

  const coordinatorBoards = activeBoards.filter((s) => s.run.coordinatorTile === tile.id);

  const menuItems: ContextMenuEntry[] = note
    ? noteMenuItems
    : tasks
    ? [pinItem, fullscreenItem, 'separator', closeItem]
    : runView
    ? runViewMenuItems
    : [
        ...coordinatorBoards.map((s) => ({ label: `Open board: ${s.run.title}`, onSelect: () => boards.openBoard(s.run.id, tile.id, s.run.repo) })),
        { label: 'Rename', icon: <Pencil size={15} strokeWidth={1.75} />, onSelect: startRename },
        { label: 'Duplicate', icon: <CopyPlus size={15} strokeWidth={1.75} />, onSelect: duplicate },
        pinItem,
        notifyMuteItem,
        'separator',
        { label: 'Copy title', icon: <ClipboardCopy size={15} strokeWidth={1.75} />, onSelect: copyTitle },
        { label: 'Reveal in explorer', icon: <FolderOpen size={15} strokeWidth={1.75} />, onSelect: reveal, disabled: !tile.cwd || isRemote() },
        { label: 'Copy path', icon: <ClipboardCopy size={15} strokeWidth={1.75} />, onSelect: copyPath, disabled: !tile.cwd },
        ideItem,
        'separator',
        { label: 'Restart terminal', icon: <RotateCw size={15} strokeWidth={1.75} />, onSelect: restartTile },
        {
          label: elevated ? 'Restart as user' : 'Restart as administrator',
          icon: <ShieldCheck size={15} strokeWidth={1.75} />,
          onSelect: toggleElevated
        },
        ...linkItems,
        ...(boardMenuItem ? [boardMenuItem, 'separator'] as ContextMenuEntry[] : []),
        { label: 'Focus', icon: <Focus size={15} strokeWidth={1.75} />, onSelect: focusTile },
        fullscreenItem,
        'separator',
        closeItem
      ];

  if (otherSpaces.length > 0 && !note) {
    const moveItem: ContextMenuEntry = {
      label: 'Move to Space',
      icon: <ArrowLeftRight size={15} strokeWidth={1.75} />,
      submenu: otherSpaces.map((t) => ({
        label: t.name,
        onSelect: () => onMoveToSpace(tile.id, t.id)
      }))
    };
    const termCloseIndex = menuItems.findIndex((item) => typeof item !== 'string' && item.label === 'Close');
    if (termCloseIndex !== -1) {
      menuItems.splice(termCloseIndex, 0, moveItem, 'separator');
    }
  }

  const inset = TILE_GAP / 2;
  const ek = fullscreen ? 1 : k;
  const bodyW = fullscreen ? fsBox.width : tile.width - TILE_GAP;
  const bodyH = fullscreen ? fsBox.height : tile.height - TILE_GAP;
  const sx = fullscreen ? fsBox.x : (tile.x + inset) * k + view.x;
  const sy = fullscreen ? fsBox.y : (tile.y + inset) * k + view.y;
  const z = fullscreen || active ? 2 : 1;
  const box = fullscreen
    ? { width: bodyW, height: bodyH }
    : { width: bodyW, height: bodyH, transform: `scale(${k})`, transformOrigin: 'top left' as const };
  const term = tile.type === 'term' && live;
  const { cols: termCols, rows: termRows } = termGridOf(bodyW + TILE_GAP, bodyH + TILE_GAP - (fullscreen ? FS_HEADER_EXTRA : 0), cellW);
  const anim = fullscreen ? (exiting ? styles.fsExit : styles.fsEnter) : null;
  const cls = [styles.tile, note && styles.sticky, tile.pinned && styles.pinnedTile, note && linkActive && styles.linkActive, selected && !fullscreen && styles.selected, active && !fullscreen && styles.active, anim].filter(Boolean).join(' ');
  const gone = { display: hidden ? 'none' : undefined };
  const showTabs = note && !fullscreen && !hidden && (active || sections.length > 1);
  const tabsStyle: React.CSSProperties = {
    top: sy,
    left: sx,
    width: bodyW,
    zIndex: active ? 3 : 0,
    transform: `scale(${k})`,
    transformOrigin: 'top left',
    ['--note-body' as string]: tint?.body,
    ['--note-text' as string]: tint?.text
  };

  return (
    <>
      <div data-tile={tile.id} className={cls} style={{ top: sy, left: sx, zIndex: z, ...box, ...gone, ...noteTint }}>
        <div
          className={styles.header}
          data-window-drag={fullscreen || undefined}
          onPointerUp={endDrag}
          onPointerDown={startDrag}
          onPointerMove={onDrag}
          onPointerCancel={endDrag}
          onContextMenu={openMenu}
        >
          {progress && !note && (
            <span
              className={progress.state === 2 ? `${styles.progressBar} ${styles.progressError}` : styles.progressBar}
              style={{ width: `${progress.pct}%` }}
            />
          )}
          {renaming ? (
            <input
              ref={renameRef}
              className={note ? styles.noteTitle : styles.renameInput}
              value={draft}
              placeholder={note ? 'Note' : tile.autoTitle || 'Terminal'}
              onBlur={commitRename}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={onRenameKey}
              onPointerDown={stopDrag}
              onDoubleClick={(e) => e.stopPropagation()}
              autoFocus
            />
          ) : (
            <span className={styles.title} data-empty={note && !noteTitle} onDoubleClick={startTitleEdit}>
              {headerAgent && parts.icon && (
                <span className={styles.claudeMark} style={{ display: 'inline-flex', alignItems: 'center', marginRight: '4px' }}>
                  <AgentLogo agent={headerAgent} size={11} />
                </span>
              )}
              <span className={styles.label}>{noteLabel ?? label}</span>
              {parts.folder && folder && folder !== label && (
                <span className={styles.folder} data-tooltip={tile.cwd}>
                  {folder}
                </span>
              )}
              {!note && parts.branch && branchLabel && (
                <button
                  className={styles.branch}
                  onClick={openBranches}
                  onPointerDown={stopDrag}
                  data-operation={Boolean(repo?.state) || undefined}
                >
                  <GitBranch size={10} strokeWidth={2} />
                  {branchLabel}
                  {repo?.state && <span className={styles.operation}>{operationTag(repo)}</span>}
                  {repo && repo.ahead > 0 && (
                    <span className={styles.ahead} data-tooltip={`${repo.ahead} to push`}>
                      <ArrowUp size={9} strokeWidth={2.5} />
                      {commitCount(repo.ahead)}
                    </span>
                  )}
                  {repo && repo.behind > 0 && (
                    <span className={styles.behind} data-tooltip={`${repo.behind} to pull`}>
                      <ArrowDown size={9} strokeWidth={2.5} />
                      {commitCount(repo.behind)}
                    </span>
                  )}
                  <ChevronDown size={10} strokeWidth={2} />
                </button>
              )}
              {tile.notifyMuted && <BellOff className={styles.muted} size={11} strokeWidth={2} aria-label="Notifications muted" />}
              {alert && <span className={alert === 'finished' ? `${styles.alertDot} ${styles.alertDone}` : styles.alertDot} />}
            </span>
          )}
          <div className={styles.actions}>
            {!note && !runView && parts.diff && diff && (
              <span className={styles.diffStat}>
                <span className={styles.diffAdd}>+{diff.a}</span>
                <span className={styles.diffDel}>-{diff.r}</span>
              </span>
            )}
            {showBuildBtn && !fullscreen && (
              <>
                <span className={styles.actionDivider} />
                <button
                  className={buildBtnClass}
                  onClick={onBuildClick}
                  onPointerDown={stopDrag}
                  disabled={build.phase !== null}
                  aria-label={building ? 'Rebuild project' : 'Build project'}
                  data-tooltip={buildTip}
                >
                  {build.phase ? <Loader2 size={RUN_ICON} strokeWidth={2} className={styles.spin} /> : <Hammer size={RUN_ICON} strokeWidth={2} />}
                  {buildOk && <span className={`${styles.statusBadge} ${styles.badgeOk}`} />}
                  {buildFailed && <span className={`${styles.statusBadge} ${styles.badgeErr}`} />}
                </button>
                {buildBusy && (
                  <button
                    className={`${styles.action} ${styles.runBtn} ${styles.stopFill}`}
                    onClick={onBuildStop}
                    onPointerDown={stopDrag}
                    disabled={build.phase === 'killing'}
                    aria-label="Stop build"
                    data-tooltip={build.phase === 'killing' ? 'Killing process tree' : `Stop '${buildCmd}'`}
                  >
                    <Square size={RUN_ICON} strokeWidth={2} fill="currentColor" />
                  </button>
                )}
                {(building || buildFailed || build.commands.length > 1) && (
                  <button className={styles.action} onClick={onBuildCaret} onPointerDown={stopDrag} aria-label="Build menu">
                    <ChevronDown size={11} strokeWidth={2} />
                  </button>
                )}
                {!showRunBtn && <span className={styles.actionDivider} />}
              </>
            )}
            {showRunBtn && !fullscreen && (
              <>
                {!showBuildBtn && <span className={styles.actionDivider} />}
                <button
                  className={runBtnClass}
                  onClick={onRunClick}
                  onPointerDown={stopDrag}
                  disabled={run.phase !== null}
                  aria-label={running ? 'Rerun project' : 'Run project'}
                  data-tooltip={runTip}
                >
                  {runIcon}
                  {runFailed && !run.phase && <span className={`${styles.statusBadge} ${styles.badgeErr}`} />}
                </button>
                {runBusy && (
                  <button
                    className={`${styles.action} ${styles.runBtn} ${styles.stopFill}`}
                    onClick={onRunStop}
                    onPointerDown={stopDrag}
                    disabled={run.phase === 'killing'}
                    aria-label={runKillable ? 'Kill process' : 'Stop run'}
                    data-tooltip={runStopTip}
                  >
                    {runKillable ? <X size={RUN_ICON} strokeWidth={2.5} /> : <Square size={RUN_ICON} strokeWidth={2} fill="currentColor" />}
                  </button>
                )}
                {(run.status.state !== 'none' || run.commands.length > 1) && (
                  <button className={styles.action} onClick={onRunCaret} onPointerDown={stopDrag} aria-label="Run menu">
                    <ChevronDown size={11} strokeWidth={2} />
                  </button>
                )}
                <span className={styles.actionDivider} />
              </>
            )}
            {runView && (
              <span className={running ? styles.runState : `${styles.runState} ${styles.runStateErr}`}>
                {running ? 'running' : run.status.state === 'exited' ? `exit ${run.status.exitCode ?? '?'}` : ''}
              </span>
            )}
            {note && (
              <button
                className={tile.renderOnly ? `${styles.action} ${styles.rawOn}` : styles.action}
                onClick={toggleRaw}
                aria-label={tile.renderOnly ? 'Show markdown on edit' : 'Rendered only'}
                data-tooltip={tile.renderOnly ? 'Rendered' : 'Live edit'}
                style={tint ? ({ ['--note-body' as string]: tint.body, ['--note-text' as string]: tint.text }) : undefined}
              >
                <span className={styles.rawGlyph}>M</span>
              </button>
            )}
            {note && (
              <button
                className={linkedTerms.length ? `${styles.action} ${styles.linked}` : styles.action}
                onPointerDown={startLinkDrag}
                aria-label="Link note to terminal"
                style={tint ? ({ ['--note-body' as string]: tint.body, ['--note-text' as string]: tint.text }) : undefined}
              >
                <span className={styles.rawGlyph}>
                  <Link2 size={12} strokeWidth={2} />
                </span>
              </button>
            )}
            {note && (
              <button className={styles.action} onClick={copyNote} aria-label="Copy note">
                <Copy size={13} strokeWidth={2} />
              </button>
            )}
            {!note && !runView && !fullscreen && parts.history && hasHistoryButton && (
              <button
                className={historyMenu ? `${styles.action} ${styles.linked}` : styles.action}
                onClick={openHistory}
                onPointerDown={stopDrag}
                aria-label="Conversation history"
                data-tooltip="Conversations"
              >
                <History size={13} strokeWidth={2} />
              </button>
            )}
            {!note && !tasks && !runView && !fullscreen && parts.link && (
              <button
                className={linkedTerms.length ? `${styles.action} ${styles.linked}` : styles.action}
                onPointerDown={startLinkDrag}
                aria-label="Link to another terminal"
                data-tooltip="Link to agent"
              >
                <span className={styles.rawGlyph}>
                  <Link2 size={12} strokeWidth={2} />
                </span>
              </button>
            )}
            {chat && (
              <button
                className={styles.action}
                onClick={toggleChatWide}
                aria-label="Center chat"
                aria-pressed={!chatWide}
                data-tooltip={chatWide ? 'Center chat' : 'Use full width'}
              >
                <FoldHorizontal size={13} strokeWidth={2} />
              </button>
            )}
            {!note && !runView && parts.fullscreen && (
              <button className={styles.action} onClick={toggleFullscreen} aria-label="Toggle fullscreen">
                {fullscreen ? <Minimize size={13} strokeWidth={2} /> : <Maximize size={13} strokeWidth={2} />}
              </button>
            )}
            {!note && !code && !editor && !tasks && !runView && canSleep(tile) && !tile.dormant && (
              <button className={styles.action} onClick={sleepThisTile} aria-label="Stop terminal" data-tooltip="Stop terminal">
                <Power size={13} strokeWidth={2} />
              </button>
            )}
            {!note && !code && !editor && !tasks && !runView && parts.restart && !tile.dormant && (
              <button
                className={styles.action}
                onClick={restartTile}
                aria-label={chat ? 'New conversation' : 'Restart terminal'}
                data-tooltip={chat ? 'New conversation' : restarting ? 'Restarting' : 'Restart shell'}
              >
                <RotateCw size={13} strokeWidth={2} className={restarting ? styles.spin : undefined} />
              </button>
            )}
            {runView && (
              <button className={styles.action} onClick={closeTile} onPointerDown={stopDrag} aria-label="Hide output" data-tooltip="Hide (keeps running)">
                <Minus size={14} strokeWidth={2} />
              </button>
            )}
            {runView && (
              <button
                className={`${styles.action} ${styles.close}`}
                onClick={onRunViewClose}
                onPointerDown={stopDrag}
                aria-label="Stop and close"
                data-tooltip={running ? 'Stop process' : 'Close'}
              >
                <X size={14} strokeWidth={2} />
              </button>
            )}
            {!runView && !fullscreen && (
              <button className={`${styles.action} ${styles.close}`} onClick={closeTile} aria-label="Close tile">
                <X size={14} strokeWidth={2} />
              </button>
            )}
          </div>
        </div>
        <div className={chat ? `${styles.body} ${styles.chatBody}` : styles.body} onContextMenu={note ? (e) => openMenu(e, true) : undefined}>
          <ErrorBoundary fallback={tileCrash}>
            {note && (
              <NoteTile tile={tile} tab={tab} active={active} onChange={onNoteChange} onActivate={onActivate} onEditor={onNoteEditor} />
            )}
            {code && tile.cwd && tile.filePath && <DiffViewer root={tile.cwd} file={tile.filePath} mode={EMBED} />}
            {editor && tile.filePath && <EditorTile tile={tile} active={active} onActivate={onActivate} />}
            {term && tile.dormant && <DormantTerminal cwd={tile.cwd} onStart={wakeThisTile} />}
            {term && !tile.dormant && (
              <GridTerminal
                sessionId={tile.ptySessionId}
                readOnly={runView}
                cwd={runView ? tile.runCwd : tile.cwd}
                onCwd={onCwd}
                onOscTitle={onOscTitle}
                onAgentActive={setAgentType}
                onClaudeStatus={onClaudeStatus}
                onClaudeDiff={onClaudeDiff}
                onProgress={onProgress}
                restart={restart}
                elevated={elevated}
                active={active}
                visible={visible && !hidden}
                tileId={tile.id}
                cols={termCols}
                rows={termRows}
                onContextMenu={openMenu}
              />
            )}
            {tile.type === 'orch' && (
              <OrchBoard
                runId={tile.runId ?? ''}
                tileId={tile.id}
                cwd={tile.cwd ?? ''}
                onPatchOrchTile={(patch) => onPatchOrchTile(tile.id, patch)}
              />
            )}
            {tile.type === 'chat' && (
              <ChatTile
                tile={tile}
                active={active}
                onActivate={onActivate}
                onPatchTile={(patch) => onPatchChatTile(tile.id, patch)}
                onDiff={onClaudeDiff}
                controlsRef={chatControls}
              />
            )}
            {tasks && <TasksTile sourceId={tile.taskSource ?? ''} visible={visible && !hidden} />}
            {!note && !code && !editor && !term && !tasks && tile.type !== 'orch' && tile.type !== 'chat' && (
              <div className={styles.placeholder}>{tile.type !== 'term' ? label : ''}</div>
            )}
          </ErrorBoundary>
        </div>
      </div>
      {showTabs && (
        <NoteTabs
          current={tab}
          raised={active}
          actions={tabActions}
          style={tabsStyle}
          tabs={sections.map((s) => ({ name: s.name, empty: !s.text.trim() }))}
        />
      )}
      {!fullscreen && (
        <div data-tile={tile.id} className={styles.handles} style={{ top: sy, left: sx, zIndex: z, ...box, ...gone }}>
          {HANDLES.map((dir) => (
            <div
              key={dir}
              data-dir={dir}
              className={styles.handle}
              onPointerUp={endResize}
              onPointerMove={onResizeMove}
              onPointerCancel={endResize}
              onPointerDown={startResize(dir)}
            />
          ))}
        </div>
      )}
      {menu && <ContextMenu x={menu.x} y={menu.y} items={menuItems} onClose={closeMenu} />}
      {runMenu && <ContextMenu x={runMenu.x} y={runMenu.y} items={runMenuItems} onClose={closeRunMenu} />}
      {buildMenu && <ContextMenu x={buildMenu.x} y={buildMenu.y} items={buildMenuItems} onClose={closeBuildMenu} />}
      {historyMenu && historyAgent && tile.cwd && (
        <HistoryMenu
          x={historyMenu.x}
          y={historyMenu.y}
          cwd={tile.cwd}
          agent={historyAgent}
          tileId={tile.ptySessionId ?? tile.id}
          onPick={resumeConversation}
          onClose={closeHistory}
        />
      )}
      {historyMenu && chat && tile.cwd && <ChatHistoryMenu cwd={tile.cwd} onClose={closeHistory} onPick={resumeChat} onOpenHit={openChatHit} />}
      {killMenu && (
        <ContextMenu
          x={killMenu.x}
          y={killMenu.y}
          items={[
            { label: `Kill ${run.status.cmd ?? 'process'}`, icon: <X size={15} strokeWidth={1.75} />, danger: true, onSelect: killRun },
            { label: 'Cancel', onSelect: closeKillMenu }
          ]}
          onClose={closeKillMenu}
        />
      )}
      {branchLocal && tile.cwd && (
        <BranchMenu
          k={ek}
          cwd={tile.cwd}
          anchor={{ x: sx + branchLocal.x * ek, y: sy + branchLocal.y * ek }}
          zIndex={z}
          snapshot={branches.snapshot}
          loading={branches.loading}
          error={branches.error}
          onClose={closeBranches}
          onSnapshot={branches.setSnapshot}
          onError={branches.setError}
        />
      )}
    </>
  );
};

const sameStatus = (a: TileStatus, b: TileStatus): boolean =>
  a.live === b.live && a.active === b.active && a.hidden === b.hidden && a.visible === b.visible &&
  a.selected === b.selected && a.fullscreen === b.fullscreen && a.alert === b.alert;

const sameLink = (a: TileLink, b: TileLink): boolean =>
  a.active === b.active &&
  a.target?.id === b.target?.id && a.target?.name === b.target?.name &&
  a.linkedTerms.length === b.linkedTerms.length &&
  a.linkedTerms.every((t, i) => t.id === b.linkedTerms[i].id && t.name === b.linkedTerms[i].name);

// The canvas re-renders on every click (active tile, selection, alerts). status and link are rebuilt
// each time, so compare them by value: only the tiles whose state changed render again.
export default React.memo(
  TileFrame,
  (a, b) => a.tile === b.tile && a.view === b.view && sameStatus(a.status, b.status) && sameLink(a.link, b.link)
);
