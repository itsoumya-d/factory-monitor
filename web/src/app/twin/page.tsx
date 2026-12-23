import type { Metadata } from "next";
import TwinPage from "@/twin/ui/TwinPage";

export const metadata: Metadata = {
  title: "Factory twin",
  description: "Check the sizes of a factory, choose robots that fit, and watch them work.",
};

export default function Page() {
  return <TwinPage />;
}
