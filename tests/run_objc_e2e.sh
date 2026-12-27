#!/usr/bin/env bash
# E2E test: Objective-C and Objective-C++ (issues #244, #254)
# Verifies:
#  1. Classes, protocols, categories, methods and properties are entities,
#     through the CLI and the MCP server
#  2. Messages, properties and C functions are linked, across .h, .m, .mm and
#     .c, by a full index and by each file indexed again alone
#  3. A .m file of MATLAB declares nothing
#  4. An edited header binds again the unchanged files sending its messages
#  5. Short names, several properties in one declaration, `++` in an argument
#     and blocks that each branch of an #if opens (issues #257 to #260)
#
# Usage: ./tests/run_objc_e2e.sh
# When KNOT_E2E_EXTERNAL_DB is set, the databases are expected to be already
# running.
set -euo pipefail

RED='\033[0;31m'; GREEN='\033[0;32m'; BLUE='\033[0;34m'; NC='\033[0m'
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/knot_bins.sh"
source "$SCRIPT_DIR/lib/e2e_db.sh"
source "$SCRIPT_DIR/lib/neo4j_query.sh"
source "$SCRIPT_DIR/lib/scratch_repo.sh"
COMPOSE_FILE="$SCRIPT_DIR/docker-compose.e2e.yml"
WORK_DIR=$(mktemp -d)
REPO=objc-e2e

cleanup() {
    local exit_code=$?
    [ $exit_code -eq 0 ] || echo -e "\n${RED}Objective-C E2E tests failed!${NC}"
    if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
        docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    fi
    rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM

echo -e "${BLUE}Objective-C E2E Test${NC}"
if [[ -z "${KNOT_E2E_EXTERNAL_DB:-}" ]]; then
    docker compose -f "$COMPOSE_FILE" down -v 2>/dev/null || true
    docker compose -f "$COMPOSE_FILE" up -d --wait
    sleep 5
fi
knot_build_bins

export KNOT_NEO4J_URI="$E2E_NEO4J_URI" KNOT_NEO4J_USER="neo4j" KNOT_NEO4J_PASSWORD="e2e_test_password"
export KNOT_QDRANT_URL="$E2E_QDRANT_URL" KNOT_QDRANT_COLLECTION="knot_objc_e2e"

pass() { echo -e "${GREEN}✓ $1${NC}"; }

# ── The tree ────────────────────────────────────────────
APP="$WORK_DIR/app"
mkdir -p "$APP"
cat > "$APP/Startable.h" <<'SRC'
@protocol Startable <NSObject>
- (void)start;
@end
SRC
cat > "$APP/Pump.h" <<'SRC'
#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

@interface Pump : NSObject

/** Tells the flow. */
- (int)flowAt:(int)speed;
@end

NS_ASSUME_NONNULL_END
SRC
cat > "$APP/Motor.h" <<'SRC'
#import "Startable.h"
@class Pump;

@interface Base : NSObject
- (void)log:(NSString *)format, ...;
@end

/// Moves things.
@interface Motor : Base <Startable>
@property (nonatomic) int speed;
@property (nonatomic, strong, nullable) Pump *pump;
- (void)startWithSpeed:(int)speed;
@end

@interface Motor (Extra)
- (void)boost;
@end
SRC
cat > "$APP/Motor.m" <<'SRC'
#import "Motor.h"
#import "Pump.h"

@implementation Motor
- (void)startWithSpeed:(int)speed {
    self.speed = speed;
    [_pump flowAt:motor_scale(speed)];
    [super log:@"%d", speed];
    dispatch_async(queue, ^{ [self boost]; });
}
- (void)start { [self startWithSpeed:1]; }
@end
SRC
printf 'int motor_scale(int speed) { return speed * 2; }\n' > "$APP/scale.c"
cat > "$APP/use.m" <<'SRC'
#import "Motor.h"
void run(Motor *m) { [m startWithSpeed:3]; }
void any(id<Startable> it) { [it start]; }
SRC
printf 'namespace eng { class Engine { public: int turn(int by); }; }\n' > "$APP/engine.hpp"
cat > "$APP/bridge.mm" <<'SRC'
#include "engine.hpp"
#import "Motor.h"
int bridge(eng::Engine *engine, Motor *motor) {
    auto twice = [&](int by) { [motor startWithSpeed:engine->turn(by)]; };
    twice(2);
    return motor_scale(1);
}
SRC
# MATLAB, whose functions are those of nothing here.
printf '%% @interface Motor\nfunction y = plot(x)\n  y = [x; start(x)];\nend\n' > "$APP/plot.m"

edges() {
    neo4j_query_rows "MATCH (a:Entity {repo_name: '$REPO'})-[r:CALLS|EXTENDS|IMPLEMENTS]->(b:Entity)
        WITH a.fqn + ' ' + type(r) + ' ' + b.fqn AS edge RETURN DISTINCT edge ORDER BY edge"
}

EDGES='Motor EXTENDS Base
Motor IMPLEMENTS Startable
Motor::start CALLS Motor::startWithSpeed:
Motor::startWithSpeed: CALLS Base::log:
Motor::startWithSpeed: CALLS Motor::boost
Motor::startWithSpeed: CALLS Pump::flowAt:
Motor::startWithSpeed: CALLS motor_scale
any CALLS Startable::start
bridge CALLS Motor::startWithSpeed:
bridge CALLS eng::Engine::turn
bridge CALLS motor_scale
run CALLS Motor::startWithSpeed:'
scratch_expect_every_run "$APP" "$REPO" edges "$EDGES" Motor.h Pump.h Startable.h Motor.m use.m bridge.mm scale.c plot.m
pass "1. messages, properties and C functions are linked, whichever file is indexed alone"

KINDS=$(scratch_rows "MATCH (e:Entity {repo_name: '$REPO'}) WHERE e.kind STARTS WITH 'objc_' AND e.file_path <> 'Motor.m'
    WITH e.kind + ' ' + e.name + ' ' + e.fqn AS x RETURN x ORDER BY x")
scratch_expect "$KINDS" "objc_category Motor(Extra) Motor,objc_class Base Base,objc_class Motor Motor,objc_class Pump Pump,objc_method boost Motor::boost,objc_method flowAt: Pump::flowAt:,objc_method log: Base::log:,objc_method start Startable::start,objc_method startWithSpeed: Motor::startWithSpeed:,objc_property pump Motor::pump,objc_property speed Motor::speed,objc_protocol Startable Startable" "entities"
scratch_expect "$(scratch_rows "MATCH (c:Entity {repo_name: '$REPO', name: 'Motor'})-[:CONTAINS]->(m) WITH DISTINCT m.name AS x RETURN x ORDER BY x")" \
    "boost,pump,speed,start,startWithSpeed:" "members of Motor"
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$REPO', file_path: 'plot.m'}) RETURN e.name")" "" "entities of a MATLAB file"
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$REPO'}) WHERE e.docstring <> '' RETURN e.name + ': ' + e.docstring ORDER BY e.name")" \
    "Motor: Moves things.,flowAt:: Tells the flow." "documentation"
pass "2. types, methods and properties are entities, and MATLAB is none"

for name in startWithSpeed: Motor::startWithSpeed: Motor.startWithSpeed:; do
    scratch_expect "$(scratch_callers "$name" "$REPO")" "bridge,run,start" "callers of $name"
done
for name in boost Motor::boost Motor.boost; do
    scratch_expect "$(scratch_callers "$name" "$REPO")" "startWithSpeed:" "callers of $name"
done
EXPLORED=$("$KNOT_CLI_BIN" explore Motor.h -r "$REPO" 2>/dev/null) || true
grep -qF "startWithSpeed:" <<<"$EXPLORED" || scratch_fail "explore Motor.h: $EXPLORED"
MCP=$(printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"explore_file\",\"arguments\":{\"file_path\":\"Pump.h\",\"repo_name\":\"$REPO\"}}}" \
    | "$KNOT_MCP_BIN" 2>/dev/null | tail -n 1)
for expected in "Classes (Objective-C)" "flowAt:" "- (int)flowAt:(int)speed"; do
    grep -qF -- "$expected" <<<"$MCP" || scratch_fail "explore_file Pump.h lacks '$expected': $MCP"
done
pass "3. the CLI and the MCP server find them"

# use.m and Motor.m stay as they are.
sed -i.bak 's/^- (int)flowAt:(int)speed;/- (int)flowAt:(int)speed mode:(int)mode;/' "$APP/Pump.h"
sed -i.bak 's/^- (void)startWithSpeed:(int)speed;//' "$APP/Motor.h"
rm "$APP"/*.bak
scratch_index "$APP" "$REPO"
CHANGED=$(edges)
if grep -q "flowAt" <<<"$CHANGED" || ! grep -qx "run CALLS Motor::startWithSpeed:" <<<"$CHANGED"; then
    scratch_fail "after the headers changed: $CHANGED"
fi
scratch_index "$APP" "$REPO" --clean
scratch_expect "$CHANGED" "$(edges)" "an incremental run against a full one"
pass "4. an edited header binds again the files sending its messages"

FORMS="$WORK_DIR/forms"
REPO=objc-forms-e2e
mkdir -p "$FORMS"
cat > "$FORMS/Lamp.h" <<'SRC'
@protocol Lamp
- (void)on;
- (BOOL)ok;
- (void)off;
@end
SRC
cat > "$FORMS/Grid.h" <<'SRC'
@interface Grid : NSObject
- (void)add:(int)a to:(int)b;
- (void)paint;
@end
SRC
cat > "$FORMS/Grid.m" <<'SRC'
@implementation Grid
- (void)add:(int)a to:(int)b {
#if TARGET_OS_IPHONE
    if (a > 1) {
#else
    if (a > 2) {
#endif
        [self paint];
    }
}
- (void)paint { [self add:1 to:2]; }
@end
SRC
cat > "$FORMS/Panel.h" <<'SRC'
@interface Panel : NSObject
@property int width, height;
@property (nonatomic, strong) Grid *front, *back;
@end
SRC
cat > "$FORMS/use.m" <<'SRC'
#import "Grid.h"
#import "Lamp.h"
#import "Panel.h"
void useLamp(id<Lamp> l) { [l on]; [l ok]; [l off]; }
void usePanel(Panel *p) { [p setHeight:[p width]]; [p.back paint]; }
void increment(Grid *g, int i) { [g add:i++ to:1]; }
void decrement(Grid *g, int i) { [g add:i-- to:1]; }
SRC
EDGES='Grid::add:to: CALLS Grid::paint
Grid::paint CALLS Grid::add:to:
decrement CALLS Grid::add:to:
increment CALLS Grid::add:to:
useLamp CALLS Lamp::off
useLamp CALLS Lamp::ok
useLamp CALLS Lamp::on
usePanel CALLS Grid::paint
usePanel CALLS Panel::height
usePanel CALLS Panel::width'
scratch_expect_every_run "$FORMS" "$REPO" edges "$EDGES" Lamp.h Grid.h Grid.m Panel.h use.m
scratch_expect "$(scratch_rows "MATCH (e:Entity {repo_name: '$REPO', kind: 'objc_property'}) RETURN e.fqn + ' ' + e.signature AS x ORDER BY x")" \
    "Panel::back @property (nonatomic, strong) Grid *front, *back,Panel::front @property (nonatomic, strong) Grid *front, *back,Panel::height @property int width, height,Panel::width @property int width, height" "properties"
pass "5. short names, several properties, postfix operators and conditional blocks are read"

echo -e "\n${GREEN}✓ All Objective-C E2E tests passed!${NC}"
