import type { Metadata } from "next";
import { Suspense } from "react";

import { Devices } from "@/components/devices";

export const metadata: Metadata = { title: "Devices" };

export default function Page() {
  return (
    <Suspense>
      <Devices />
    </Suspense>
  );
}
