import { ArrowLeftRight, CircleAlert, MonitorSmartphone } from "lucide-react";
import { useState } from "react";
import { Link, useParams } from "react-router";

import { Button } from "../../components/Button.tsx";
import { EmptyState } from "../../components/EmptyState.tsx";
import { Notice } from "../../components/Notice.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { StatusDot } from "../../components/StatusDot.tsx";
import { type Kiosk, useKiosks } from "../../lib/kiosks.ts";
import { formatClockTime } from "../../lib/time.ts";
import { PATHS } from "../../navigation.ts";
import { useAuth } from "../auth/index.ts";
import { readCameraDeviceId } from "./cameraStorage.ts";
import { CameraSelectRow } from "./CameraSelectRow.tsx";
import { ChoiceGroup } from "./ChoiceGroup.tsx";
import { ComplianceBlockNotice } from "./ComplianceBlockNotice.tsx";
import { type MissingComplianceItem, useComplianceStatus } from "./kioskApi.ts";
import { LOCK_CHOICES, MODE_CHOICES } from "./kioskLabels.ts";
import { type ReadinessCheck, ReadinessPanel } from "./ReadinessPanel.tsx";
import { TakeoverDialog } from "./TakeoverDialog.tsx";
import { type CameraController, useCamera } from "./useCamera.ts";
import { useLaunchKiosk } from "./useLaunchKiosk.ts";

const SIXTEEN_HOURS = "Stays signed in for up to 16 hours";

/**
 * `/kiosks/:kioskId`, guarded by `kiosk.activate` in a dashboard session.
 * Sets up one named `Kiosk` on this device: camera, mode, and Guard
 * presence, then launches it fullscreen (FR-001, NFR-002).
 */
export function KioskLauncherPage() {
  const { kioskId } = useParams<{ kioskId: string }>();
  const kiosks = useKiosks(true);
  const camera = useCamera(readCameraDeviceId());
  const kiosk = kiosks.data?.find((item) => item.id === kioskId);

  if (kiosks.isPending) {
    return (
      <PageFrame title="Kiosk">
        <p role="status" className="text-muted">
          Loading the Kiosk…
        </p>
      </PageFrame>
    );
  }

  if (!kiosk) {
    return (
      <PageFrame title="Kiosk">
        <EmptyState
          icon={CircleAlert}
          title={kiosks.isError ? "Couldn't load this Kiosk" : "Kiosk not found"}
          action={
            kiosks.isError ? (
              <Button onClick={() => void kiosks.refetch()}>Try again</Button>
            ) : (
              <Link to={PATHS.home} className="font-medium text-link hover:underline">
                Back to home
              </Link>
            )
          }
        >
          {kiosks.isError
            ? "The server didn't answer. Check the connection and try again."
            : "It may have been removed. Pick another Kiosk from the list."}
        </EmptyState>
      </PageFrame>
    );
  }

  return <KioskLauncher key={kiosk.id} kiosk={kiosk} camera={camera} />;
}

function statusLine(kiosk: Kiosk): string {
  if (!kiosk.is_active) {
    return "Turned off. An Admin can turn it back on in Kiosk settings.";
  }
  if (!kiosk.active_session) {
    return "Not running. Set it up on this device below.";
  }
  const since = formatClockTime(kiosk.active_session.activated_at);
  const by = kiosk.active_session.operator.display_name;
  return `Running${since ? ` since ${since}` : ""}, started by ${by}.`;
}

function gateCheck(
  missingFromLaunch: MissingComplianceItem[] | null,
  status: ReturnType<typeof useComplianceStatus>["data"],
): ReadinessCheck {
  const label = "DO 003 checklist";
  if (missingFromLaunch) {
    return { label, tone: "bad", value: `${missingFromLaunch.length} missing` };
  }
  if (!status) {
    return { label, tone: "neutral", value: "Checked at launch" };
  }
  if (!status.gate_enforced) {
    return { label, tone: "neutral", value: "Not enforced" };
  }
  const missing = status.items.filter((item) => !item.complete).length;
  return missing > 0
    ? { label, tone: "bad", value: `${missing} of ${status.items.length} missing` }
    : { label, tone: "ok", value: `All ${status.items.length} attested` };
}

function kioskCheck(kiosk: Kiosk): ReadinessCheck {
  if (!kiosk.is_active) {
    return { label: kiosk.name, tone: "bad", value: "Turned off" };
  }
  return kiosk.active_session
    ? { label: kiosk.name, tone: "mid", value: "Will take over", icon: ArrowLeftRight }
    : { label: kiosk.name, tone: "ok", value: "Free" };
}

function cameraCheck(camera: CameraController): ReadinessCheck {
  if (camera.status === "live") {
    return { label: "Camera", tone: "ok", value: "Ready" };
  }
  if (camera.status === "error") {
    return { label: "Camera", tone: "bad", value: camera.error === "denied" ? "Blocked" : "Not working" };
  }
  return { label: "Camera", tone: "neutral", value: "Starting…" };
}

function KioskLauncher({ kiosk, camera }: { kiosk: Kiosk; camera: CameraController }) {
  const { can } = useAuth();
  const canOpenChecklist = can("settings.institution.manage");
  const compliance = useComplianceStatus(canOpenChecklist);
  const [mode, setMode] = useState(kiosk.mode);
  const [lockMode, setLockMode] = useState(kiosk.lock_mode);
  const launcher = useLaunchKiosk(kiosk);

  const choices = { mode, lock_mode: lockMode, cameraDeviceId: camera.deviceId };
  const preMissing =
    compliance.data && compliance.data.gate_enforced && !compliance.data.gate_passes
      ? compliance.data.items.filter((item) => !item.complete)
      : null;
  const missing = launcher.gateMissing ?? preMissing;
  const checks = [gateCheck(launcher.gateMissing, compliance.data), kioskCheck(kiosk), cameraCheck(camera)];

  return (
    <PageFrame
      title={kiosk.name}
      actions={<span className="text-[12.5px] text-muted">{SIXTEEN_HOURS}</span>}
    >
      <header className="mb-5 flex items-start gap-3">
        <span className="grid size-10 flex-none place-items-center rounded-[10px] border border-line bg-surface text-muted">
          <MonitorSmartphone aria-hidden="true" className="size-5" strokeWidth={1.75} />
        </span>
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-[21px] leading-tight font-semibold tracking-tight">{kiosk.name}</h1>
            <span className="inline-flex items-center gap-1.5 rounded-full border border-line bg-surface px-2 py-0.5 text-xs font-medium text-muted">
              <StatusDot tone={kiosk.active_session ? "running" : "idle"} />
              {kiosk.active_session ? "Running" : "Not running"}
            </span>
          </div>
          <p className="mt-1 text-muted">{statusLine(kiosk)}</p>
        </div>
      </header>

      {missing && <ComplianceBlockNotice missing={missing} canOpenChecklist={canOpenChecklist} />}
      {kiosk.active_session && (
        <Notice
          tone="warn"
          icon={ArrowLeftRight}
          title="Launching here takes over this Kiosk."
          className="mb-5"
        >
          <p>
            The session started by {kiosk.active_session.operator.display_name} is signed out right
            away. You'll be asked to confirm.
          </p>
        </Notice>
      )}
      {launcher.error && (
        <Notice tone="stop" icon={CircleAlert} role="alert" title={launcher.error} className="mb-5" />
      )}

      <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_320px]">
        <div className="grid min-w-0 content-start gap-7">
          <CameraSelectRow camera={camera} />
          <ChoiceGroup
            legend="Mode"
            help="What a scan does at this entrance."
            choices={MODE_CHOICES}
            value={mode}
            onChange={setMode}
            disabled={launcher.launching}
          />
          <ChoiceGroup
            legend="Guard presence"
            help="Decides whether Guard actions ask for a password or PIN."
            choices={LOCK_CHOICES}
            value={lockMode}
            onChange={setLockMode}
            disabled={launcher.launching}
          />
        </div>
        <ReadinessPanel
          camera={camera}
          checks={checks}
          launching={launcher.launching}
          launchDisabled={!kiosk.is_active || camera.status !== "live"}
          onLaunch={() => launcher.launch(choices)}
        />
      </div>

      {launcher.takeover && (
        <TakeoverDialog
          kioskName={kiosk.name}
          session={launcher.takeover}
          busy={launcher.launching}
          onConfirm={() => launcher.confirmTakeover(choices)}
          onCancel={launcher.cancelTakeover}
        />
      )}
    </PageFrame>
  );
}
