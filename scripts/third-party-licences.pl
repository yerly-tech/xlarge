#!/usr/bin/env perl
# The third-party licence file of a build (the internal licence scan of
# 2026-12-10, section 5 item 3).
#
#   scripts/third-party-licences.pl <out-dir> <web-dir> [--offline]
#
# Writes two files into <out-dir>:
#
#   THIRD-PARTY-LICENSES.txt  every crate the workspace builds into a binary
#     (normal and build dependencies from `cargo metadata`, every target, so
#     Harbor's macOS and Windows crates are in it too; dev-dependencies are
#     not shipped and not listed), each with its licence expression and the
#     licence, notice and copyright files its package carries; the fonts the
#     server compiles in (src/platform/fonts) with their licences; and every
#     production npm package of the web client (package-lock.json entries
#     without "dev": true), read from <web-dir>/node_modules.
#   SurrealDB-BUSL-1.1.txt    the full Business Source License 1.1 text of
#     SurrealDB. BUSL-1.1
#     asks that the licence be displayed conspicuously on each copy.
#
# Identical texts are printed once and referred to after that, so the file
# stays readable. Perl with its core modules only: the build image has it and
# nothing has to be installed or compiled first.
use strict;
use warnings;
use JSON::PP;
use File::Basename qw(dirname);
use File::Path qw(make_path);

my ($out, $web, @rest) = @ARGV;
die "usage: $0 <out-dir> <web-dir> [--offline]\n" unless defined $out && defined $web;
my $offline = grep { $_ eq '--offline' } @rest;

sub slurp {
    my ($path) = @_;
    open(my $fh, '<:raw', $path) or die "$path: $!\n";
    local $/;
    my $text = <$fh>;
    close $fh;
    return $text;
}

# Licence, notice and copyright files at the top of a package folder, and in
# a LICENSES/ folder beside them.
sub licence_files {
    my ($dir) = @_;
    my @found;
    opendir(my $dh, $dir) or return ();
    for my $name (sort readdir $dh) {
        my $path = "$dir/$name";
        if (-f $path && $name =~ /^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE|AUTHORS)/i) {
            push @found, $path;
        } elsif (-d $path && $name =~ /^LICEN[CS]ES$/i) {
            opendir(my $inner, $path) or next;
            push @found, map { "$path/$_" } grep { -f "$path/$_" } sort readdir $inner;
            closedir $inner;
        }
    }
    closedir $dh;
    return @found;
}

my %seen_text;    # normalised text -> its number
my $texts = 0;
my $body = '';

sub add_file {
    my ($label, $path) = @_;
    my $text = slurp($path);
    (my $key = $text) =~ s/\s+/ /g;
    if (my $n = $seen_text{$key}) {
        $body .= "  $label: the same text as [text $n]\n";
        return;
    }
    $texts++;
    $seen_text{$key} = $texts;
    $body .= "  $label: [text $texts]\n" . ('-' x 80) . "\n$text";
    $body .= "\n" unless $text =~ /\n\z/;
    $body .= ('-' x 80) . "\n";
}

# The crates.
my @cmd = ('cargo', 'metadata', '--format-version', '1', '--locked');
push @cmd, '--offline' if $offline;
open(my $meta, '-|', @cmd) or die "cargo metadata: $!\n";
my $json = do { local $/; <$meta> };
close $meta or die "cargo metadata failed\n";
my $metadata = JSON::PP->new->decode($json);

my %package = map { $_->{id} => $_ } @{ $metadata->{packages} };
my %workspace = map { $_ => 1 } @{ $metadata->{workspace_members} };
my %node = map { $_->{id} => $_ } @{ $metadata->{resolve}{nodes} };
my %reached;
my @queue = @{ $metadata->{workspace_members} };
while (my $id = shift @queue) {
    next if $reached{$id}++;
    for my $dep (@{ $node{$id}{deps} || [] }) {
        # A dev-dependency is built for tests only, never shipped.
        my $shipped = grep { !defined $_->{kind} || $_->{kind} eq 'build' } @{ $dep->{dep_kinds} || [] };
        push @queue, $dep->{pkg} if $shipped;
    }
}
my @crates = sort { $a->{name} cmp $b->{name} || $a->{version} cmp $b->{version} }
    map { $package{$_} } grep { !$workspace{$_} } keys %reached;

my $surrealdb;
$body .= ('=' x 80) . "\nRUST CRATES (" . scalar(@crates) . ")\n" . ('=' x 80) . "\n\n";
my @bare;
for my $crate (@crates) {
    my $dir = dirname($crate->{manifest_path});
    my $licence = $crate->{license} // ($crate->{license_file} ? "see $crate->{license_file}" : 'not stated');
    my $where = $crate->{repository} // 'crates.io';
    $body .= "$crate->{name} $crate->{version}\n  licence: $licence\n  source: $where\n";
    my @files = licence_files($dir);
    if (my $named = $crate->{license_file}) {
        my $path = "$dir/$named";
        push @files, $path if -f $path && !grep { $_ eq $path } @files;
    }
    if (@files) {
        add_file(substr($_, length($dir) + 1), $_) for @files;
    } else {
        push @bare, "$crate->{name} $crate->{version} ($licence)";
        $body .= "  (the package carries no licence file; its licence is the one named above)\n";
    }
    $body .= "\n";
    $surrealdb = "$dir/LICENSE" if $crate->{name} eq 'surrealdb';
}

# The licence texts of the crates above that carry no licence file, by name.
if (@bare) {
    $body .= ('=' x 80) . "\nLICENCE TEXTS FOR THE CRATES ABOVE THAT CARRY NO LICENCE FILE\n" . ('=' x 80) . "\n\n";
    $body .= "  $_\n" for @bare;
    $body .= "\n";
    my $root_dir = $metadata->{workspace_root};
    # Apache-2.0: the text in LICENSES/, which is also this product's future licence.
    add_file('Apache-2.0 (the text of LICENSES/Apache-2.0.txt)', "$root_dir/LICENSES/Apache-2.0.txt");
    # MPL-2.0: the text a crate in the build ships.
    my ($mpl) = grep { ($_->{license} // '') eq 'MPL-2.0' && -f dirname($_->{manifest_path}) . '/LICENSE' } @crates;
    add_file("MPL-2.0 (the text $mpl->{name} ships)", dirname($mpl->{manifest_path}) . '/LICENSE') if $mpl;
    $body .= "  MIT:\n" . ('-' x 80) . "\n" . <<'MIT' . ('-' x 80) . "\n\n";
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
MIT
    $body .= "  Any other identifier above: its text is at https://spdx.org/licenses/<identifier>.html.\n\n";
}

# The fonts the server compiles in.
my $root = $metadata->{workspace_root};
my $fonts = "$root/src/platform/fonts";
$body .= ('=' x 80) . "\nFONTS COMPILED INTO THE SERVER (src/platform/fonts, from typst-assets 0.15.1)\n" . ('=' x 80) . "\n\n";
opendir(my $fd, $fonts) or die "$fonts: $!\n";
my @font_files = sort grep { /\.(otf|ttf)$/ } readdir $fd;
closedir $fd;
$body .= "  $_\n" for @font_files;
$body .= "\n  Libertinus Serif: SIL Open Font License 1.1 (OFL-1.1).\n"
    . "  DejaVu Sans Mono: the Bitstream Vera and Arev font terms.\n"
    . "  New Computer Modern Math: GUST Font License 1.0.\n\n";
add_file("src/platform/fonts/" . substr($_, length($fonts) + 1), $_)
    for map { "$fonts/$_" } sort grep { /^LICENSE/ } do { opendir(my $d, $fonts); readdir $d };
$body .= "\n";

# hayagriva, through typst: its CSL styles and locales are CC-BY-SA-3.0.
$body .= ('=' x 80) . "\nCITATION STYLES (hayagriva, through typst)\n" . ('=' x 80) . "\n\n"
    . "  The CSL styles and locales in hayagriva's archive are licensed under the\n"
    . "  Creative Commons Attribution-ShareAlike 3.0 licence (CC-BY-SA-3.0); hayagriva's\n"
    . "  NOTICE, printed with the hayagriva crate above, names them and their authors.\n\n";

# The web client's production packages.
my $lock_path = "$web/package-lock.json";
my $lock = JSON::PP->new->decode(slurp($lock_path));
my @npm;
for my $key (sort keys %{ $lock->{packages} }) {
    next unless $key =~ m{^node_modules/};
    my $entry = $lock->{packages}{$key};
    next if $entry->{dev};
    push @npm, [$key, $entry];
}
$body .= ('=' x 80) . "\nWEB CLIENT PACKAGES (npm, production, " . scalar(@npm) . ")\n" . ('=' x 80) . "\n\n";
for my $item (@npm) {
    my ($key, $entry) = @$item;
    (my $name = $key) =~ s{^.*node_modules/}{};
    my $dir = "$web/$key";
    die "$dir is missing: run npm ci in $web first\n" unless -d $dir;
    $body .= "$name $entry->{version}\n  licence: " . ($entry->{license} // 'not stated') . "\n";
    my @files = licence_files($dir);
    add_file(substr($_, length($dir) + 1), $_) for @files;
    $body .= "  (the package carries no licence file; its licence is the one named above)\n" unless @files;
    if ($name eq 'zxing-wasm') {
        $body .= "  Its WebAssembly is built from zxing-cpp and zint, whose licence texts the\n"
            . "  package does not carry (not yet verified; see the licence scan).\n";
    }
    $body .= "\n";
}

die "the surrealdb crate is not in the build\n" unless $surrealdb && -f $surrealdb;

make_path($out);
my $head = "Third-party licences of Yerly XL\n\n"
    . "Generated by scripts/third-party-licences.pl from Cargo.lock and\n"
    . "src/apps/web/package-lock.json. Yerly XL itself is FSL-1.1-ALv2 (LICENSE, NOTICE).\n"
    . "SurrealDB is under the Business Source License 1.1; its full text is in\n"
    . "SurrealDB-BUSL-1.1.txt beside this file, and printed again with the crates below.\n\n";
open(my $fh, '>:raw', "$out/THIRD-PARTY-LICENSES.txt") or die "$out: $!\n";
print $fh $head, $body;
close $fh;

open(my $busl, '>:raw', "$out/SurrealDB-BUSL-1.1.txt") or die "$out: $!\n";
print $busl "SurrealDB is used under the Business Source License 1.1. You may not use\n"
    . "SurrealDB as a Database Service as defined below.\n\n"
    . ('=' x 80) . "\nSurrealDB (the surrealdb crates)\n" . ('=' x 80) . "\n\n"
    . slurp($surrealdb);
close $busl;

printf "%d crates, %d npm packages, %d distinct texts, %d crates without a licence file\n",
    scalar(@crates), scalar(@npm), $texts, scalar(@bare);
print "wrote $out/THIRD-PARTY-LICENSES.txt and $out/SurrealDB-BUSL-1.1.txt\n";
