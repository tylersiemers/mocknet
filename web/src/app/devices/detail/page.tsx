import type { Metadata } from "next";
import { Suspense } from "react";

import { DeviceDetail } from "@/components/device-detail";

export const metadata: Metadata = { title: "Device" };

export default function Page() {
  return (
    <Suspense>
      <DeviceDetail />
    </Suspense>
  );
}
