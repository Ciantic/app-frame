import { z } from "zod";
import {
  ApiClient,
  ApiError,
  ProblemError,
  UnexpectedApiError,
  batch,
  transaction,
  type HttpOperation,
} from "../src/index.ts";

const OrderErrorSchema = z.discriminatedUnion("error", [
  z.object({ error: z.literal("invalidOrder") }),
  z.object({ error: z.literal("notFound"), orderId: z.string() }),
]);
type OrderError = z.infer<typeof OrderErrorSchema>;

export function verifyCapabilities(
  client: ApiClient,
  txOp: HttpOperation<{ readonly id: string }, OrderError, true, true>,
  batchOnlyOp: HttpOperation<boolean, never, true, false>,
  standaloneOp: HttpOperation<string, never, false, false>,
): void {
  // 1. Standalone (non-batchable) operations:
  //    allowed in direct exec/safeExec, rejected in batch() and transaction().
  void client.exec(standaloneOp);
  void client.safeExec(standaloneOp);

  // @ts-expect-error non-batchable operation cannot be passed to batch()
  void batch([standaloneOp]);

  // @ts-expect-error non-batchable operation cannot be passed to transaction()
  void transaction([standaloneOp]);

  // 2. Batchable but non-transactional operations:
  //    allowed in exec/safeExec and batch(), rejected in transaction().
  void client.exec(batchOnlyOp);
  void batch([batchOnlyOp]);
  void batch([transaction([txOp]), batchOnlyOp]);

  // @ts-expect-error non-transactional operation cannot be passed to transaction()
  void transaction([batchOnlyOp]);

  // @ts-expect-error non-transactional operation cannot be passed to nested transaction()
  void transaction([txOp, transaction([batchOnlyOp])]);

  // 3. Empty batch() and transaction() are rejected at compile time.
  // @ts-expect-error batch() requires at least one operation
  void batch([]);

  // @ts-expect-error transaction() requires at least one operation
  void transaction([]);
}

// 4. Tuple result inference and error narrowing.
export async function verifyInference(
  client: ApiClient,
  txOp: HttpOperation<{ readonly id: string }, OrderError, true, true>,
  batchOnlyOp: HttpOperation<boolean, never, true, false>,
  standaloneOp: HttpOperation<string, never, false, false>,
): Promise<void> {
  const [txResult, flag] = await client.exec(
    batch([transaction([txOp, transaction([txOp])]), batchOnlyOp]),
  );

  const _id: string = txResult.results[0].id;
  const _nestedId: string = txResult.results[1].results[0].id;
  const _flag: boolean = flag;
  void [_id, _nestedId, _flag];

  const safe = await client.safeExec(txOp);
  if (!safe.ok) {
    if (safe.error instanceof UnexpectedApiError) {
      const _code: string = safe.error.code;
      void _code;
    } else if (safe.error instanceof ProblemError) {
      if (safe.error.body.type === "/problems/permission-denied") {
        const status: 403 = safe.error.body.status;
        void status;
      }
    } else {
      const _typed: ApiError<OrderError> = safe.error;
      switch (_typed.body.error) {
        case "invalidOrder":
          break;
        case "notFound": {
          const _orderId: string = _typed.body.orderId;
          void _orderId;
          break;
        }
      }
    }
  }

  const standaloneSafe = await client.safeExec(standaloneOp);
  if (!standaloneSafe.ok) {
    const error: ProblemError | UnexpectedApiError = standaloneSafe.error;
    void error;
  }
}
