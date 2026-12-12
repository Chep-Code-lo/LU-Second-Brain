export function bindInspector(document: Document, invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>): () => Promise<unknown>;
