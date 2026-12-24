import type { Metadata } from "next";

import { Faults } from "@/components/faults";

export const metadata: Metadata = { title: "Faults" };

export default function Page() {
  return <Faults />;
}
