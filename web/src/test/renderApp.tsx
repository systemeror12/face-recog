import { render } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";

import { AppProviders } from "../AppProviders.tsx";
import { createQueryClient } from "../lib/queryClient.ts";
import { appRoutes } from "../routes.tsx";

/** Renders the full SPA at `path` with a memory router and no query retries. */
export function renderApp(path = "/") {
  const router = createMemoryRouter(appRoutes, { initialEntries: [path] });
  const user = userEvent.setup();
  const view = render(
    <AppProviders queryClient={createQueryClient({ retry: false })}>
      <RouterProvider router={router} />
    </AppProviders>,
  );
  return { ...view, router, user };
}
