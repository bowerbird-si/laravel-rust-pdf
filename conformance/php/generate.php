<?php

declare(strict_types=1);

use Barryvdh\DomPDF\Facade\Pdf;
use Barryvdh\DomPDF\ServiceProvider;
use Composer\InstalledVersions;
use Illuminate\Foundation\Application;
use Illuminate\Support\Facades\Facade;
use Symfony\Component\Process\Process;

require $argv[1] . '/vendor/autoload.php';

function jsonFile(string $path, array $value): void
{
    $json = json_encode($value, JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES);
    if (file_put_contents($path, $json . "\n") === false) {
        throw new RuntimeException("Cannot write $path");
    }
}

function inspect(array $args): string
{
    return (new Process($args, null, ['LC_ALL' => 'C', 'TZ' => 'UTC']))->mustRun()->getOutput();
}

function appForCase(string $base): Application
{
    foreach (['public', 'storage/fonts', 'views', 'disk'] as $directory) {
        mkdir("$base/$directory", 0755, true);
    }
    Facade::clearResolvedInstances();
    $app = new Application($base);
    $app->instance('config', new Illuminate\Config\Repository([
        'view' => ['paths' => ["$base/views"], 'compiled' => "$base/storage"],
        'filesystems' => ['disks' => ['fixture' => ['driver' => 'local', 'root' => "$base/disk", 'throw' => true]]],
    ]));
    $app->register(Illuminate\Filesystem\FilesystemServiceProvider::class);
    $app->register(Illuminate\View\ViewServiceProvider::class);
    $app->register(ServiceProvider::class);
    Facade::setFacadeApplication($app);
    return $app;
}

function pdfFacts(string $bytes, string $path, array $input): array
{
    file_put_contents($path, $bytes);
    if (!preg_match('/^%PDF-([0-9]+\.[0-9]+)\r?\n/', $bytes, $version)) {
        throw new RuntimeException('Invalid PDF header');
    }
    $info = inspect(['pdfinfo', '-enc', 'UTF-8', $path]);
    if (!preg_match('/^Pages:\s+(\d+)$/m', $info, $pageCount)) {
        throw new RuntimeException('PDF reader did not report page count');
    }
    $count = (int) $pageCount[1];
    $boxes = inspect(['pdfinfo', '-box', '-f', '1', '-l', (string) $count, $path]);
    preg_match_all('/^Page\s+(\d+)\s+MediaBox:\s+(-?[\d.]+)\s+(-?[\d.]+)\s+(-?[\d.]+)\s+(-?[\d.]+)$/m', $boxes, $matches, PREG_SET_ORDER);
    if (count($matches) !== $count) {
        throw new RuntimeException('PDF reader did not report all page boxes');
    }
    $facts = [
        'header_valid' => true,
        'pdf_version' => $version[1],
        'page_count' => $count,
        'media_boxes_pt' => array_map(static fn ($match) => array_map('floatval', array_slice($match, 2)), $matches),
    ];
    if (isset($input['text_probes'])) {
        $raw = inspect(['pdftotext', '-enc', 'UTF-8', '-layout', $path, '-']);
        $pages = explode("\f", $raw);
        $facts['text_pages'] = [];
        foreach ($input['text_probes'] as $probe) {
            $found = [];
            foreach (array_slice($pages, 0, $count) as $index => $page) {
                if (str_contains(preg_replace('/\s+/u', ' ', $page), $probe)) {
                    $found[] = $index + 1;
                }
            }
            $facts['text_pages'][$probe] = $found;
        }
    }
    if (isset($input['position_probe'])) {
        $doc = new DOMDocument();
        $doc->loadXML(inspect(['pdftotext', '-bbox', '-enc', 'UTF-8', $path, '-']), LIBXML_NONET);
        foreach ($doc->getElementsByTagName('word') as $word) {
            if ($word->textContent === $input['position_probe']) {
                $facts['first_position_pt'] = [
                    'left' => round((float) $word->getAttribute('xMin'), 2),
                    'top' => round((float) $word->getAttribute('yMin'), 2),
                ];
                break;
            }
        }
        if (!isset($facts['first_position_pt'])) {
            throw new RuntimeException('Position probe not found');
        }
    }
    if (!empty($input['inspect_info'])) {
        foreach (['Title', 'Author', 'Subject', 'Keywords', 'Creator', 'Producer'] as $key) {
            preg_match('/^' . $key . ':[ \t]*(.*)$/m', $info, $field);
            $facts['info'][$key] = $field[1] ?? null;
        }
    }
    if (!empty($input['inspect_images'])) {
        $images = inspect(['pdfimages', '-list', $path]);
        $facts['image_count'] = preg_match_all('/^\s*\d+\s+\d+\s+image\s/m', $images);
    }
    if (isset($input['rgb_probe'])) {
        $pixels = inspect(['pdftoppm', '-r', '72', '-f', '1', '-l', '1', $path]);
        if (!preg_match('/^P6\n(\d+) (\d+)\n255\n/', $pixels, $header)) {
            throw new RuntimeException('Unexpected raster probe format');
        }
        $raster = substr($pixels, strlen($header[0]));
        if (strlen($raster) !== (int) $header[1] * (int) $header[2] * 3) {
            throw new RuntimeException('Incomplete raster probe');
        }
        $rgb = pack('C3', ...$input['rgb_probe']);
        $found = false;
        for ($offset = 0; ($offset = strpos($raster, $rgb, $offset)) !== false; $offset++) {
            if ($offset % 3 === 0) {
                $found = true;
                break;
            }
        }
        $facts['rgb_present'] = $found;
    }
    if (!empty($input['inspect_fonts'])) {
        $fonts = inspect(['pdffonts', $path]);
        $facts['embedded_font_with_unicode'] = (bool) preg_match('/\s+yes\s+(yes|no)\s+yes\s+\d+\s+\d+$/m', $fonts);
    }
    if (!empty($input['inspect_urls'])) {
        $urls = inspect(['pdfinfo', '-url', $path]);
        preg_match_all('/^\s*\d+\s+Annotation\s+(\S+)$/m', $urls, $matches);
        $facts['annotation_urls'] = $matches[1];
    }
    return $facts;
}

function dispatch(Application $app, array $case): array
{
    $input = $case['input'];
    $base = $app->basePath();
    $op = $case['op'];
    if ($op === 'config') {
        $config = $app['config']->get('dompdf');
        $config['options']['font_dir'] = $config['options']['font_cache'] = '<storage>/fonts';
        $config['options']['temp_dir'] = '<system-temp>';
        $config['options']['chroot'] = '<app>';
        return [
            'published' => $config,
            'effective_remote_enabled' => $app->make('dompdf')->getOptions()->getIsRemoteEnabled(),
        ];
    }
    if ($op === 'fresh') {
        $first = Pdf::setPaper('letter', 'landscape');
        $second = Pdf::loadHTML('<p>First document only</p>');
        return ['same_instance' => $first === $second, 'second_orientation' => $second->getPaperOrientation()];
    }

    $pdf = $app->make('dompdf.wrapper');
    if (isset($input['paper'])) {
        $pdf->setPaper($input['paper'], $input['orientation'] ?? 'portrait');
    }
    if (isset($input['options'])) {
        $pdf->setOption($input['options']);
    }
    if (isset($input['replace_options'])) {
        $pdf->setOptions($input['replace_options'], $input['merge_defaults'] ?? false);
    }
    if ($op === 'options') {
        $options = $pdf->getOptions();
        return ['dpi' => $options->getDpi(), 'font' => $options->getDefaultFont(), 'default_paper' => $options->getDefaultPaperSize()];
    }
    if ($op === 'base') {
        $pdf->setBaseHost($input['host'])->setProtocol($input['protocol'])->setBasePath($input['path'])
            ->setHttpContext(['http' => ['timeout' => $input['timeout']]]);
        return [
            'host' => $pdf->getBaseHost(), 'protocol' => $pdf->getProtocol(), 'path' => $pdf->getBasePath(),
            'timeout' => stream_context_get_options($pdf->getHttpContext())['http']['timeout'],
            'remote_enabled' => $pdf->getOptions()->getIsRemoteEnabled(),
        ];
    }

    $html = $input['html'] ?? '<p>Paper specimen</p>';
    foreach ($input['assets'] ?? [] as $asset => $data) {
        if (!in_array($asset, ['image.png', 'image.jpg', 'image.svg'], true)) {
            throw new InvalidArgumentException("Invalid fixture asset $asset");
        }
        file_put_contents("$base/public/$asset", base64_decode($data, true));
    }
    switch ($op) {
        case 'load_file':
            file_put_contents("$base/public/input.html", $html);
            $pdf->setProtocol("file://")->loadFile("$base/public/input.html");
            break;
        case 'load_file_default_protocol':
            file_put_contents("$base/public/input.html", $html);
            try {
                $pdf->loadFile("$base/public/input.html");
                return ['allowed' => true];
            } catch (Exception $error) {
                if (!str_contains($error->getMessage(), 'protocol is not supported')) {
                    throw $error;
                }
                return ['allowed' => false];
            }
        case 'load_view':
            file_put_contents("$base/views/report.blade.php", $input['template']);
            $pdf->loadView('report', $input['data'], $input['merge_data'] ?? []);
            break;
        case 'denied_file':
            $pdf->setOption('chroot', ["$base/public"]);
            file_put_contents("$base/outside.html", '<p>Outside content</p>');
            try {
                $pdf->setProtocol("file://")->loadFile("$base/outside.html");
                return ['allowed' => true];
            } catch (Exception $error) {
                if (!str_contains(strtolower($error->getMessage()), 'chroot')) {
                    throw $error;
                }
                return ['allowed' => false];
            }
        case 'denied_remote':
            try {
                $pdf->setProtocol('https://')->loadFile('https://fixture.invalid/report.html');
                return ['allowed' => true];
            } catch (Exception $error) {
                if (!str_contains(strtolower($error->getMessage()), 'remote')) {
                    throw $error;
                }
                return ['allowed' => false];
            }
        case 'render':
        case 'download':
        case 'stream':
        case 'save':
        case 'warnings':
            $pdf->loadHTML($html);
            break;
        default:
            throw new InvalidArgumentException("Unknown oracle operation $op");
    }
    if (isset($input['info'])) {
        $pdf->addInfo($input['info']);
    }

    $path = "$base/result.pdf";
    if ($op === 'download' || $op === 'stream') {
        try {
            $response = isset($input['filename']) ? $pdf->$op($input['filename']) : $pdf->$op();
        } catch (InvalidArgumentException $error) {
            if (!($input['probe_filename_rejection'] ?? false)) {
                throw $error;
            }
            return ['rejected' => true];
        }
        $bytes = $response->getContent();
        return [
            'response' => [
                'status' => $response->getStatusCode(),
                'content_type' => $response->headers->get('Content-Type'),
                'content_disposition' => $response->headers->get('Content-Disposition'),
                'content_length' => $response->headers->has('Content-Length') ? [
                    'matches_body' => (int) $response->headers->get('Content-Length') === strlen($bytes),
                ] : null,
            ],
            'pdf' => pdfFacts($bytes, $path, $input),
        ];
    }

    if ($op === 'warnings') {
        $pdf->setWarnings($input['show']);
        try {
            $bytes = $pdf->output();
        } catch (Exception $error) {
            if (!$input['show'] || !str_contains($error->getMessage(), 'missing.png')) {
                throw $error;
            }
            return ['warning_error' => true];
        }
        return ['warning_error' => false, 'pdf' => pdfFacts($bytes, $path, $input)];
    }

    if ($op === 'save') {
        $target = $path;
        $argument = null;
        if ($input['mode'] !== 'local') {
            $target = "$base/disk/saved.pdf";
            $argument = $input['mode'] === 'explicit_disk' ? 'fixture' : null;
            if ($argument === null) {
                $app['config']->set('dompdf.disk', 'fixture');
            }
        }
        $returned = $pdf->save($input['mode'] === 'local' ? $path : 'saved.pdf', $argument);
        return ['chainable' => $returned === $pdf, 'pdf' => pdfFacts(file_get_contents($target), $path, $input)];
    }

    return ['pdf' => pdfFacts($pdf->output($input['output_options'] ?? []), $path, $input)];
}

$conformance = dirname(__DIR__);
$files = [];
$total = 0;
$ids = [];
foreach (glob("$conformance/cases/*.json") as $path) {
    $group = basename($path, '.json');
    $name = "$group.json";
    $json = file_get_contents($path);
    $cases = json_decode($json, flags: JSON_THROW_ON_ERROR)->cases;
    $inputs = json_decode($json, true, flags: JSON_THROW_ON_ERROR)['cases'];
    foreach ($inputs as $index => $case) {
        $id = $case['id'];
        if (!preg_match('/^[a-z0-9-]+$/D', $id) || isset($ids[$id])) {
            throw new InvalidArgumentException("Invalid or duplicate case ID $id");
        }
        $ids[$id] = true;
        try {
            $cases[$index]->php = dispatch(appForCase("$argv[1]/$id"), $case);
        } catch (Throwable $error) {
            throw new RuntimeException("Oracle case $id failed", 0, $error);
        }
    }
    jsonFile("$conformance/fixtures/$name", ['group' => $group, 'cases' => $cases]);
    $files[] = $name;
    $total += count($cases);
}
$packages = [];
foreach (['barryvdh/laravel-dompdf', 'dompdf/dompdf', 'dompdf/php-font-lib', 'dompdf/php-svg-lib', 'laravel/framework', 'symfony/http-foundation'] as $name) {
    $packages[$name] = InstalledVersions::getPrettyVersion($name);
}
jsonFile("$conformance/fixtures/manifest.json", [
    'format_version' => 1,
    'generated_by' => ['generator' => 'conformance/php/generate.php', 'php' => PHP_VERSION, 'packages' => $packages],
    'files' => $files,
    'case_count' => $total,
]);
