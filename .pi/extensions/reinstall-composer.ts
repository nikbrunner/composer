import { resolve } from "node:path";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const projectRoot = resolve(import.meta.dirname, "../..");

export default function reinstallComposer(pi: ExtensionAPI): void {
	if (process.env.PI_SUBAGENT_CHILD === "1") return;

	let sentBack = false;
	pi.on("before_agent_start", () => {
		sentBack = false;
	});

	pi.on("agent_before_settle", async (event, ctx) => {
		if (event.outcome !== "completed") return;

		const { code, stdout, stderr } = await pi.exec("bash", [".agents/hooks/reinstall-composer.sh", "--plain"], {
			cwd: projectRoot,
		});
		const message = code === 0 ? stdout.trim() : `Composer reinstall failed: ${stderr.trim() || `exit ${code}`}`;
		if (!message) return;
		if (ctx.hasUI) ctx.ui.notify(message, code === 0 ? "info" : "error");
		else console.error(message);

		if (code === 0 || sentBack) return;
		sentBack = true;
		return {
			entries: [
				...event.entries,
				{ type: "custom_message", customType: "reinstall-composer", content: message, display: false },
			],
			continue: true,
		};
	});
}
