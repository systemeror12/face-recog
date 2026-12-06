import { useState } from "react";
import { createBrowserRouter, RouterProvider } from "react-router";

import { AppProviders } from "./AppProviders.tsx";
import { appRoutes } from "./routes.tsx";

/** The SPA: providers around the browser router. */
export default function App() {
  const [router] = useState(() => createBrowserRouter(appRoutes));
  return (
    <AppProviders>
      <RouterProvider router={router} />
    </AppProviders>
  );
}
