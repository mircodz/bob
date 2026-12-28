import React, { createContext, useContext } from "react";
import type {
  ApprovalOptions,
  AttachmentData,
  ContentSearchPage,
  PermissionGrant,
  Receipt,
} from "./types/bob";

export interface BobTransport {
  openExternalUrl?: (url: string) => Promise<void>;
  getToolOutput: (operationId: string) => Promise<string>;
  getEntryText: (threadId: string, sequence: number) => Promise<string>;
  getAttachment: (attachmentId: string, sessionId?: string) => Promise<AttachmentData>;
  searchContent: (params: {
    query: string;
    workspace?: string | null;
    sessionId?: string | null;
    threadId?: string | null;
    beforeSequence?: number | null;
    limit?: number;
  }) => Promise<ContentSearchPage>;
  getApprovalOptions: (
    operationId: string,
    revision: number,
    sessionId?: string
  ) => Promise<ApprovalOptions>;
  stopJob: (jobId: string, sessionId?: string) => Promise<Receipt>;
  decideApproval: (
    operationId: string,
    revision: number,
    approve: boolean,
    grant?: PermissionGrant | null,
    sessionId?: string
  ) => Promise<Receipt>;
  answerQuestion: (
    operationId: string,
    revision: number,
    answer: string,
    sessionId?: string
  ) => Promise<Receipt>;
  decidePlan: (
    operationId: string,
    revision: number,
    approve: boolean,
    feedback?: string | null,
    sessionId?: string
  ) => Promise<Receipt>;
}

const TransportContext = createContext<BobTransport | null>(null);

export const BobTransportProvider: React.FC<{
  value: BobTransport;
  children: React.ReactNode;
}> = ({ value, children }) => (
  <TransportContext.Provider value={value}>{children}</TransportContext.Provider>
);

export function useBobTransport(): BobTransport {
  const ctx = useContext(TransportContext);
  if (!ctx) {
    throw new Error("useBobTransport must be used within a BobTransportProvider");
  }
  return ctx;
}
