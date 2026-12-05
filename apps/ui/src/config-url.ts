// Where the deploy's defaults are: config.json beside the worker's script,
// at the site's root under licash-web-serve and under a path (as
// /licash/) on GitHub Pages.
export const configURL = (workerURL: string) => new URL("config.json", workerURL).href;
