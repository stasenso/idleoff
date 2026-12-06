import { openAsBlob } from 'node:fs';

const {
    GITHUB_REF_NAME: tag,
    GITHUB_API_URL: apiUrl,
    GITHUB_REPOSITORY: repository,
    GITEA_TOKEN: token,
} = process.env;

if (!/^v\d{1,3}\.\d{1,3}\.\d{1,5}$/.test(tag) || !apiUrl || !repository || !token) {
    throw new Error('Publishing requires an MSI version tag and Gitea workflow credentials.');
}

const releases = new URL(`repos/${repository}/releases`, `${apiUrl.replace(/\/$/, '')}/`);
const name = `IdleOff-${tag.slice(1)}-x64.msi`;
const msi = await openAsBlob(new URL(`../target/installer/${name}`, import.meta.url));

async function request(path, method = 'GET', body) {
    const headers = { Authorization: `token ${token}` };
    if (typeof body === 'string') {
        headers['Content-Type'] = 'application/json';
    }
    const response = await fetch(`${releases}${path}`, {
        method, headers, body, redirect: 'error', signal: AbortSignal.timeout(60000),
    });
    if (method === 'GET' && response.status === 404) {
        return null;
    }
    if (!response.ok) {
        throw new Error(`Gitea API ${method} ${path || '/'} failed with HTTP ${response.status}.`);
    }
    return response.json();
}

const release = await request(`/tags/${tag}`) ?? await request('', 'POST', JSON.stringify({
    tag_name: tag, name: `IdleOff ${tag}`, draft: true,
}));

if (!release.assets?.some(asset => asset.name === name)) {
    const form = new FormData();
    form.set('attachment', msi, name);
    await request(`/${release.id}/assets?${new URLSearchParams({ name })}`, 'POST', form);
}
if (release.draft) {
    await request(`/${release.id}`, 'PATCH', JSON.stringify({ draft: false }));
}
console.log(`Gitea release ${tag} includes ${name}.`);
