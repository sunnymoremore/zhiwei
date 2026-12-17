// App assembly: the shell owns global providers, the route table is declared as an object, and the auth gate can specify the redirect target for unauthenticated users.
// Adding a page now only touches the route table instead of nesting another guard in the JSX.
import type { ReactNode } from 'react';
import { Navigate, useRoutes, BrowserRouter, type RouteObject } from 'react-router-dom';
import AppShell from './Shell';
import { AuthProvider, useAuth } from './session';
import Login from './pages/SignIn';
import { UIProvider } from './overlays';
import { ErrorBoundary } from './components/ErrorBoundary';

function BootIndicator() {
  return (
    <div className="center-screen">
      <div className="spinner" />
    </div>
  );
}

interface AccessGateProps {
  children: ReactNode;
  to?: string;
}

/** Show a loading animation while session state is unknown; redirect only once signed-out is confirmed, so a refresh does not flash the login box. */
function AccessGate({ children, to = '/login' }: AccessGateProps) {
  const { user, loading } = useAuth();
  if (loading) return <BootIndicator />;
  if (!user) return <Navigate to={to} replace />;
  return <>{children}</>;
}

const pageRoutes: RouteObject[] = [
  { path: '/login', element: <Login /> },
  {
    path: '*',
    element: (
      <AccessGate>
        <AppShell />
      </AccessGate>
    ),
  },
];

function Pages() {
  return useRoutes(pageRoutes);
}

// 路由树 + 全局 Provider + Router/Boundary 装配都收在本模块，启动入口（boot.tsx）保持一行调用。
function RoutedTree() {
  return (
    <UIProvider>
      <AuthProvider>
        <Pages />
      </AuthProvider>
    </UIProvider>
  );
}

export default function Root() {
  return (
    <ErrorBoundary>
      <BrowserRouter>
        <RoutedTree />
      </BrowserRouter>
    </ErrorBoundary>
  );
}
