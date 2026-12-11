import { z } from "zod";

/**
 * Wire format for a single operation entry in `POST /api/batch`.
 */
export type BatchRequestEntry = {
  readonly kind: "request";
  readonly id?: string;
  readonly operationId: string;
  readonly query?: string;
  readonly body?: unknown;
};

/**
 * Wire format for a transactional block entry in `POST /api/batch`.
 */
export type BatchTransactionEntry = {
  readonly kind: "transaction";
  readonly id?: string;
  readonly abortParentOnFailure?: boolean;
  readonly operations: readonly BatchEntry[];
};

/**
 * Wire format for an entry in a `POST /api/batch` request array.
 */
export type BatchEntry = BatchRequestEntry | BatchTransactionEntry;

/**
 * Wire format for a single operation result in a `POST /api/batch` response array.
 */
export type BatchRequestEntryResult = {
  readonly kind: "request";
  readonly id?: string;
  readonly status: number;
  readonly body?: unknown;
};

/**
 * Wire format for a transactional block result in a `POST /api/batch` response array.
 */
export type BatchTransactionEntryResult = {
  readonly kind: "transaction";
  readonly id?: string;
  readonly committed: boolean;
  readonly results: readonly BatchEntryResult[];
};

/**
 * Wire format for an entry in a `POST /api/batch` response array.
 */
export type BatchEntryResult = BatchRequestEntryResult | BatchTransactionEntryResult;

/**
 * Zod v4 schema validating the recursive `POST /api/batch` response array items.
 */
export const BatchEntryResultSchema: z.ZodType<BatchEntryResult> = z.discriminatedUnion("kind", [
  z.object({
    kind: z.literal("request"),
    id: z.exactOptional(z.string()),
    status: z.number(),
    body: z.exactOptional(z.unknown()),
  }),
  z.object({
    kind: z.literal("transaction"),
    id: z.exactOptional(z.string()),
    committed: z.boolean(),
    results: z.array(z.lazy(() => BatchEntryResultSchema)),
  }),
]);
