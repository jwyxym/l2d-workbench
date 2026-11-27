import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const projectRoot = fileURLToPath(new URL(".", import.meta.url));
const vendorScripts = ["node_modules/pixi.js/dist/browser/pixi.min.js", "vendor/live2dcubismcore.min.js", "node_modules/pixi-live2d-display/dist/cubism4.min.js"];
const vendorLicenses = ["node_modules/pixi.js/LICENSE", "node_modules/pixi-live2d-display/LICENSE"];
export default {
	root: projectRoot,
	base: "./",
	publicDir: false,
	build: {
		outDir: resolve(projectRoot, "../dist"),
		emptyOutDir: true,
		minify: false,
		cssMinify: false,
		sourcemap: false,
		modulePreload: false
	},
	plugins: [{
		name: "inline-frontend",
		enforce: "post",
		generateBundle(_options, bundle) {
			const html = bundle["index.html"];
			if (!html || html.type !== "asset") throw new Error("Vite 未生成 index.html");
			let content = String(html.source).replace(/^\uFEFF/, "");
			const inlined = new Set();
			for (const [name, item] of Object.entries(bundle)) {
				if (item.type === "chunk" && item.isEntry) {
					const script = `<script type="module" crossorigin src="./${name}"></script>`;
					if (!content.includes(script)) throw new Error(`找不到入口脚本引用: ${name}`);
					content = content.replace(script, () => `<script type="module">${item.code.replace(/<\/script/gi, "<\\/script")}</script>`);
					inlined.add(name);
					delete bundle[name];
				} else if (item.type === "asset" && name.endsWith(".css")) {
					const css = `<link rel="stylesheet" crossorigin href="./${name}">`;
					if (!content.includes(css)) throw new Error(`找不到样式引用: ${name}`);
					content = content.replace(css, () => `<style>${String(item.source).replace(/<\/style/gi, "<\\/style")}</style>`);
					inlined.add(name);
					delete bundle[name];
				}
			}
			const remaining = Object.keys(bundle).filter((name) => name !== "index.html" && !inlined.has(name));
			if (remaining.length) throw new Error(`前端包含未内联的文件: ${remaining.join(", ")}`);
			const licenseText = vendorLicenses.map((path) => readFileSync(resolve(projectRoot, path), "utf8").replace(/--/g, "- -")).join("\n\n");
			const vendor = vendorScripts.map((path) => `<script>${readFileSync(resolve(projectRoot, path), "utf8").replace(/<\/script/gi, "<\\/script")}</script>`).join("\n");
			if (!content.includes('<script type="module">')) throw new Error("找不到应用入口脚本");
			content = content.replace('<script type="module">', () => `${vendor}\n<script type="module">`);
			html.source = `<!--\n${licenseText}\n-->\n${content}`;
		}
	}]
};
