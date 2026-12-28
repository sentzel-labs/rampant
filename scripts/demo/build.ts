import { linux, root } from "./env";
import { must } from "./proc";

/** Builds the binaries a demo runs, and the app with `app` as Cargo's
 * arguments. Two builds: one with rampant-app would unify the GPUI graph's
 * dependency features into rampantd's. */
export async function build(app?: string[]): Promise<void> {
  const cargo = ["cargo", "build", "--manifest-path", `${root}/Cargo.toml`];
  const packages = ["rampant", "rampant-daemon", "rampant-shim", "rampant-fake"];
  if (!linux) packages.push("rampant-device-shim");
  await must([...cargo, ...packages.flatMap((name) => ["-p", name])]);
  if (app) await must([...cargo, ...app]);
}
