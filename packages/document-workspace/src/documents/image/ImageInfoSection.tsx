// Camera section for the Info inspector. Read only. The camera details load when the section opens;
// the location is private, so it is read and shown only after the user asks for it.
import { useEffect, useState, type ReactNode } from "react";
import {
  imageErrorMessage,
  readCameraDetails,
  readImageLocation,
  type CameraDetailsWire,
  type GeoPointWire,
  type ImagePixelSize,
} from "./imageCommands.js";

type LoadState<T> =
  | { status: "loading" }
  | { status: "ready"; value: T }
  | { status: "failed"; message: string };

export function ImageInfoSection({
  path,
  size,
}: {
  path: string;
  /** Pixel size of the image, from the viewer. */
  size: ImagePixelSize | null;
}) {
  const [details, setDetails] = useState<LoadState<CameraDetailsWire>>({ status: "loading" });
  const [location, setLocation] = useState<LoadState<GeoPointWire | null> | null>(null);

  useEffect(() => {
    let alive = true;
    setDetails({ status: "loading" });
    setLocation(null);
    readCameraDetails(path)
      .then((value) => {
        if (alive) setDetails({ status: "ready", value });
      })
      .catch((error: unknown) => {
        if (alive) setDetails({ status: "failed", message: imageErrorMessage(error) });
      });
    return () => {
      alive = false;
    };
  }, [path]);

  const showLocation = () => {
    setLocation({ status: "loading" });
    readImageLocation(path)
      .then((value) => setLocation({ status: "ready", value }))
      .catch((error: unknown) => setLocation({ status: "failed", message: imageErrorMessage(error) }));
  };

  return (
    <section
      aria-labelledby="vr-image-info-title"
      className="mb-2 rounded-xl bg-paper/[0.04] px-3 py-2.5 ring-1 ring-inset ring-line"
    >
      <h3 id="vr-image-info-title" className="mb-2 font-sans text-chrome-sm font-semibold text-paper">
        Camera
      </h3>
      {details.status === "loading" ? (
        <p className="m-0 font-sans text-chrome-sm text-muted">Reading camera details…</p>
      ) : details.status === "failed" ? (
        <p role="alert" className="m-0 font-sans text-chrome-sm text-muted">
          {details.message}
        </p>
      ) : (
        <CameraRows details={details.value} size={size} />
      )}
      {details.status === "ready" ? (
        <div className="mt-2.5">
          {location === null ? (
            <button
              type="button"
              onClick={showLocation}
              className="vr-press vr-focus rounded-md px-2 py-1 font-sans text-chrome-sm text-copper-hi ring-1 ring-inset ring-line hover:bg-paper/10"
            >
              Show location
            </button>
          ) : (
            <LocationView location={location} onHide={() => setLocation(null)} />
          )}
          <p className="mb-0 mt-1.5 font-sans text-chrome-xs leading-relaxed text-muted-2">
            The location is private. It is read from the file only when you ask.
          </p>
        </div>
      ) : null}
    </section>
  );
}

function CameraRows({
  details,
  size,
}: {
  details: CameraDetailsWire;
  size: ImagePixelSize | null;
}) {
  const camera = [details.make, details.model].filter(Boolean).join(" ");
  const rows: Array<[string, string | null]> = [
    ["Camera", camera || null],
    ["Lens", details.lens],
    ["Captured", details.captured_at],
    ["Exposure", details.exposure],
    ["Aperture", details.aperture],
    ["ISO", details.iso === null ? null : String(details.iso)],
    ["Focal length", details.focal_length],
    ["Pixels", size ? `${size.width} × ${size.height}` : null],
  ];
  const present = rows.filter((row): row is [string, string] => row[1] !== null);
  if (present.length === 0) {
    return <p className="m-0 font-sans text-chrome-sm text-muted">No camera details in this file.</p>;
  }
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-2">
      {present.map(([label, value]) => (
        <Row key={label} label={label}>
          {value}
        </Row>
      ))}
    </dl>
  );
}

function LocationView({
  location,
  onHide,
}: {
  location: LoadState<GeoPointWire | null>;
  onHide: () => void;
}) {
  if (location.status === "loading") {
    return <p className="m-0 font-sans text-chrome-sm text-muted">Reading location…</p>;
  }
  if (location.status === "failed") {
    return (
      <p role="alert" className="m-0 font-sans text-chrome-sm text-muted">
        {location.message}
      </p>
    );
  }
  return (
    <div className="flex items-center justify-between gap-2">
      <p className="m-0 font-mono text-chrome-sm text-paper">
        {location.value
          ? `${location.value.latitude.toFixed(5)}, ${location.value.longitude.toFixed(5)}`
          : "No location in this file."}
      </p>
      <button
        type="button"
        onClick={onHide}
        className="vr-press vr-focus rounded-md px-2 py-1 font-sans text-chrome-xs text-muted hover:bg-paper/10"
      >
        Hide location
      </button>
    </div>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="whitespace-nowrap pt-px text-right font-sans text-chrome-sm leading-5 text-muted-2">
        {label}
      </dt>
      <dd className="min-w-0 truncate font-sans text-chrome-sm leading-5 text-paper" title={String(children)}>
        {children}
      </dd>
    </>
  );
}
