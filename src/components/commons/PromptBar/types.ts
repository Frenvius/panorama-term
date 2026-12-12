import type React from 'react';

import type { PromptBarSuggestion } from '~/domain/interfaces/promptBar.interface';

export type PromptSuggestion = PromptBarSuggestion;

export type SuggestTrigger =
  | { kind: 'slash' | 'model' | 'effort'; query: string }
  | { kind: 'arg'; query: string; command: string }
  | { kind: 'file'; query: string }
  | null;

export type ContentPart = { type: 'text'; content: string } | { type: 'image'; path: string };

export interface DraftState {
  text: string;
  images: string[];
}

export interface AgentSuggestHandle {
  handleKeyDown: (e: React.KeyboardEvent) => boolean;
}