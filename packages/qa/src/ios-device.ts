export interface IosDevice {
  identifier?: string;
  name?: string;
  deviceProperties?: { identifier?: string; name?: string; ddiServicesAvailable?: boolean; developerModeStatus?: string };
  hardwareProperties?: { udid?: string; productType?: string; marketingName?: string; deviceType?: string };
  connectionProperties?: { tunnelState?: string | null };
}

export interface IosDeviceReadiness {
  ready: boolean;
  id: string;
  detail: string;
}

export function iosDeviceId(device: IosDevice): string {
  return device.identifier || device.deviceProperties?.identifier || device.hardwareProperties?.udid || '';
}

export function iosDeviceReadiness(device: IosDevice): IosDeviceReadiness {
  const tunnel = device.connectionProperties?.tunnelState === undefined ? 'unknown' : device.connectionProperties.tunnelState;
  const ddi = device.deviceProperties?.ddiServicesAvailable;
  const id = iosDeviceId(device);
  const name = device.deviceProperties?.name || device.name || id || 'Unnamed device';
  const model = device.hardwareProperties?.productType || device.hardwareProperties?.marketingName || 'unknown model';
  const developerMode = device.deviceProperties?.developerModeStatus ?? 'unknown';
  const ready = tunnel !== 'unavailable' && tunnel !== 'disconnected' && tunnel !== null && ddi !== false;
  return { ready, id, detail: `${name} (${model}) id=${id} tunnel=${tunnel} ddi=${ddi ?? 'unknown'} developerMode=${developerMode}` };
}

/** The physical devices in the output of `devicectl list devices --json-output`; Macs are left out. */
export function parseIosDevices(json: string): IosDevice[] {
  const devices: IosDevice[] = JSON.parse(json)?.result?.devices ?? [];
  return devices.filter((device) => (device.deviceProperties?.name || device.name) !== 'My Mac' && device.hardwareProperties?.deviceType !== 'Mac');
}

export function findIosDevice(devices: IosDevice[], target: string): IosDevice | undefined {
  return devices.find((device) =>
    [device.identifier, device.deviceProperties?.identifier, device.hardwareProperties?.udid, device.deviceProperties?.name, device.name].includes(target),
  );
}

/** The one ready device's id, `multiple`, `not-ready`, or undefined when there is no device. */
export function selectOneIosDevice(devices: IosDevice[]): string | undefined {
  const states = devices.map(iosDeviceReadiness).filter((state) => state.id);
  const ready = states.filter((state) => state.ready);
  if (ready.length === 1) return ready[0].id;
  if (ready.length > 1) return 'multiple';
  return states.length ? 'not-ready' : undefined;
}
