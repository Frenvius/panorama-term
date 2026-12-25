import type { ChatAgentSelection, ChatProvider } from '~/domain/interfaces/chatSession.interface';

export interface MobileDevice {
  id: string;
  name: string;
  pairedAt: number;
  desktop: boolean;
}

export type RelayStatus = 'off' | 'connecting' | 'online';

export interface BrainActivity {
  chats: Record<string, number>;
  terminals: Record<string, number>;
}

export interface MobileState {
  port: number;
  remote: boolean;
  enabled: boolean;
  relay: RelayStatus;
  hostName: string;
  listening: boolean;
  defaultPort: number;
  addresses: string[];
  devices: MobileDevice[];
}

export interface TileOpenRequest {
  t: 'tile.open';
  cwd: string;
  tileId: string;
  spaceId?: string;
  group?: { id: string; title: string };
  orchWorker?: boolean;
  type?: 'chat';
  chatSessionId?: string;
  chatProvider?: ChatProvider;
}

export type TileChangeRequest =
  | { t: 'tile.rename'; tileId: string; title: string }
  | { t: 'tile.close'; tileId: string }
  | { t: 'tile.chat'; tileId: string; chatSessionId: string }
  | { t: 'tile.selection'; tileId: string; chatSelection: ChatAgentSelection };

export interface MobilePairing {
  uri: string;
  code: string;
  expiresAt: number;
}
