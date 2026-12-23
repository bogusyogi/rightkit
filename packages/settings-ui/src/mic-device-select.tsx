// The microphone picker's states: reading, failed, no devices, and a select with the system default, the devices and
// a saved device that is no longer present. The words and the class names are the host's. Imports only `react`.
import { useMemo } from "react";
import {
  resolveMicSelection,
  SYSTEM_DEFAULT_MIC,
  type MicDeviceLike,
  type MicDeviceSelection,
  type MicSelectionLabels,
} from "./mic-device-options.js";
import { useResolvedMicLabel, type UseMicDevices } from "./mic-devices.js";

export interface MicDeviceSelectLabels extends MicSelectionLabels {
  /** The select's accessible name. */
  input: string;
  loading: string;
  error(detail: string): string;
  empty: string;
  /** The text of the system-default option. */
  systemDefaultOption: string;
  /** The text of one device's option. */
  device(name: string, isDefault: boolean): string;
  /** The text of the disabled option for a saved device that is not present. */
  unavailable(name: string): string;
}

export interface MicDeviceSelectClassNames {
  loading?: string;
  error?: string;
  empty?: string;
  select?: string;
}

export type MicPickerState = "loading" | "error" | "empty" | "ready";

/** An error only replaces the list when there is no list to keep. */
export function micPickerState(loading: boolean, error: string, deviceCount: number): MicPickerState {
  if (loading) return "loading";
  if (error && deviceCount === 0) return "error";
  return deviceCount === 0 ? "empty" : "ready";
}

/** The saved device's name when the saved value selects a device that is not in the list, else null. */
export function unavailableMicName<D extends MicDeviceLike>(
  selection: MicDeviceSelection<D>,
  value: string | undefined,
  savedFallback: string,
): string | null {
  if (!value || selection.usesSystemDefault || selection.selected) return null;
  return selection.saved?.name ?? savedFallback;
}

export interface MicDeviceSelectProps<D extends MicDeviceLike> {
  /** From `useMicDevices`. */
  mic: UseMicDevices<D>;
  value: string | undefined;
  onChange(next: string): void;
  labels: MicDeviceSelectLabels;
  disabled?: boolean;
  classNames?: MicDeviceSelectClassNames;
  /** Receives the one line that says which microphone is in use. */
  onResolvedLabel?: (label: string) => void;
}

export function MicDeviceSelect<D extends MicDeviceLike>({
  mic,
  value,
  onChange,
  labels,
  disabled,
  classNames = {},
  onResolvedLabel,
}: MicDeviceSelectProps<D>) {
  const { devices, loading, error, refresh } = mic;
  const selection = useMemo(() => resolveMicSelection(devices, value), [devices, value]);
  useResolvedMicLabel(selection, labels, onResolvedLabel);

  const state = micPickerState(loading, error, devices.length);
  if (state === "loading") return <span className={classNames.loading ?? "rk-mic-loading"}>{labels.loading}</span>;
  if (state === "error") return <span className={classNames.error ?? "rk-mic-error"}>{labels.error(error)}</span>;
  if (state === "empty") return <span className={classNames.empty ?? "rk-mic-empty"}>{labels.empty}</span>;

  const missing = unavailableMicName(selection, value, labels.savedFallback);
  return (
    <select
      className={classNames.select ?? "rk-mic-select"}
      aria-label={labels.input}
      value={selection.usesSystemDefault ? SYSTEM_DEFAULT_MIC : value}
      onChange={(e) => onChange(e.target.value)}
      onFocus={refresh}
      disabled={disabled}
    >
      <option value={SYSTEM_DEFAULT_MIC}>{labels.systemDefaultOption}</option>
      {missing !== null ? (
        <option value={value} disabled>
          {labels.unavailable(missing)}
        </option>
      ) : null}
      {selection.options.map(({ device, value: optionValue }) => (
        <option key={device.platform_id ?? `${device.id}:${device.name}`} value={optionValue}>
          {labels.device(device.name, device.default)}
        </option>
      ))}
    </select>
  );
}
