import type { ClaudeState, GridFrame } from '~/domain/interfaces/pty.interface';
import type { AgentType } from './parse';

export interface AgentBarProps {
  tileId: string;
  cwd?: string;
  sessionId: string;
  active: boolean;
  send: (data: string) => boolean;
  getLines: () => string[];
  getFrame: () => GridFrame | null;
  getStructured: () => ClaudeState | null;
  focusTerminal: () => void;
  onShiftPx?: (px: number) => void;
  onAgentActive?: (type: AgentType | null) => void;
}

export interface ParsedStatus {
  mode?: string;
  model?: string;
  effort?: string;
  focused?: boolean;
  progress?: number;
  contextInfo?: string;
  windowProgress?: number;
}

export interface FooterRead {
  boxed: boolean;
  status: string[];
  uiPresent: boolean;
  questionMode: boolean;
  model?: { model: string; contextInfo?: string };
}