import { SearchX } from "lucide-react";
import { Link } from "react-router";

import { EmptyState } from "../../components/EmptyState.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { PATHS } from "../../navigation.ts";

/** Unknown dashboard path. */
export function NotFoundPage() {
  return (
    <PageFrame title="Not found" narrow>
      <EmptyState
        icon={SearchX}
        title="This page doesn't exist"
        action={
          <Link to={PATHS.home} className="text-[13.5px] font-medium text-link hover:underline">
            Back to home
          </Link>
        }
      >
        <p>Check the address, or pick a page from the sidebar.</p>
      </EmptyState>
    </PageFrame>
  );
}
