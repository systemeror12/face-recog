import { CircleAlert } from "lucide-react";

import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import { isApiError } from "../../lib/api.ts";

/** A failed page load with the server's message and a retry. */
export function LoadError({ what, error, onRetry }: { what: string; error: unknown; onRetry: () => void }) {
  return (
    <Notice tone="stop" icon={CircleAlert} role="alert" title={`${what} could not be loaded.`}>
      <p className="text-muted">{isApiError(error) ? error.message : "Try again in a moment."}</p>
      <div>
        <Button size="sm" onClick={onRetry}>
          Try again
        </Button>
      </div>
    </Notice>
  );
}
