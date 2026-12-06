import { Hammer } from "lucide-react";
import type { ReactNode } from "react";

import { EmptyState } from "./EmptyState.tsx";
import { PageFrame } from "./PageFrame.tsx";
import { PageHeader } from "./PageHeader.tsx";

export interface UpcomingPageProps {
  title: string;
  description?: string;
  /** Extra content above the placeholder, such as a read-only note. */
  children?: ReactNode;
}

/** Placeholder for a routed page whose screen lands in a later release. */
export function UpcomingPage({ title, description, children }: UpcomingPageProps) {
  return (
    <PageFrame title={title} narrow>
      <PageHeader title={title}>{description}</PageHeader>
      {children}
      <EmptyState icon={Hammer} title="This page arrives in an upcoming release">
        <p>The sign-in and permissions for this page are already in place.</p>
      </EmptyState>
    </PageFrame>
  );
}
