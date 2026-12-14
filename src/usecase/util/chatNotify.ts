import type { NotifyKind } from '~/domain/interfaces/notify.interface';
import type { ChatSessionEvent } from '~/domain/interfaces/chatSession.interface';

import { notificationPreview } from '~/usecase/util/chatFormat';

export interface ChatNotification {
  kind: NotifyKind;
  text: string | undefined;
}

const questionText = (event: Extract<ChatSessionEvent, { type: 'question_requested' }>): string => {
  const question = event.questions[0];
  if (!question) return '';
  return question.header ? `${question.header}: ${question.question}` : question.question;
};

export const chatNotification = (event: ChatSessionEvent, lastAssistant: () => string): ChatNotification | null => {
  if (event.type === 'turn_completed') {
    return { kind: 'finished', text: notificationPreview(lastAssistant()) || undefined };
  }
  if (event.type === 'permission_requested') {
    return { kind: 'permission', text: notificationPreview([event.title, event.detail].filter(Boolean).join(': ')) || undefined };
  }
  if (event.type === 'question_requested') {
    return { kind: 'permission', text: notificationPreview(questionText(event)) || undefined };
  }
  return null;
};
