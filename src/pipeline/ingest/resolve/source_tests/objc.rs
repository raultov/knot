//! Objective-C: messages, types in several parts, and calls between its files
//! and those of C and C++.

use super::super::test_utils::edges_of_tree;
use crate::models::RelationshipType;

const MOTOR: &str = r#"
=== Startable.h
@protocol Startable <NSObject>
- (void)start;
@optional
- (void)stop;
@end
=== Base.h
@interface Base : NSObject
+ (instancetype)shared;
- (instancetype)initWithName:(NSString *)name;
- (void)log:(NSString *)format, ...;
@end
=== Pump.h
#import "Base.h"
@interface Pump : Base
- (int)flowAt:(int)speed;
@end
=== Motor.h
#import "Base.h"
@class Pump;
void motor_reset(void);

/// Moves.
@interface Motor : Base <Startable>
@property (nonatomic) int speed;
@property (nonatomic, strong, nullable) Pump *pump;
@property (nonatomic, copy) NSArray<Pump *> *pumps;
- (void)startWithSpeed:(int)speed;
- (Pump *)pumpNamed:(NSString *)name at:(int)place;
@end

@interface Motor (Extra)
- (void)boost;
@end
"#;

/// The edges of type `rel_type` of [`MOTOR`] and `files` that those make.
fn edges(files: &str, rel_type: &RelationshipType) -> Vec<String> {
    edges_of_tree(&format!("{MOTOR}{}", files.trim_start()), rel_type)
}

fn calls(files: &str) -> Vec<String> {
    edges(files, &RelationshipType::Calls)
}

#[test]
fn a_message_calls_the_method_of_its_receiver() {
    let files = r#"
=== Motor.m
#import "Motor.h"
@interface Motor ()
@property (nonatomic) Pump *spare;
@end
static int helper(void) { return 1; }
@implementation Motor {
    Pump *_inner;
}
static int within(void) { return helper(); }
- (void)startWithSpeed:(int)speed
{
    self.speed = speed + within();
    [_inner flowAt:speed];
    [_pump flowAt:speed];
    [self.spare flowAt:[self.pump flowAt:1]];
    [super log:@"%d", speed];
    [self boost];
}
- (Pump *)pumpNamed:(NSString *)name at:(int)place { return self.pumps[place]; }
- (void)start { motor_reset(); }
@end
=== motor.c
void motor_reset(void) {}
=== use.m
#import "Motor.h"
void run(Motor *m) { [m startWithSpeed:3]; }
void build(void) { [[[Motor alloc] initWithName:@"a"] start]; }
void shared(void) { [[Motor shared] boost]; }
void read(Motor *m) { [[m pumpNamed:@"a" at:1] flowAt:2]; }
void loop(Motor *m) { for (Pump *p in m.pumps) { [p flowAt:1]; } }
void block(Motor *m) { later(^{ [m boost]; }, ^(Pump *p) { [p flowAt:2]; }); }
void any(id<Startable> it) { [it stop]; }
void cast(id it) { [(Motor *)it boost]; }
void set(Motor *m) { [m setSpeed:[m speed]]; }
void unknown(id it) { [it init]; [it flowAt:1]; }
void other(Pump *p) { [p boost]; [NSString string]; }
"#;
    assert_eq!(
        calls(files),
        [
            "Motor::start -> motor_reset",
            "Motor::startWithSpeed: -> Base::log:",
            "Motor::startWithSpeed: -> Motor::boost",
            "Motor::startWithSpeed: -> Pump::flowAt:",
            "Motor::startWithSpeed: -> within",
            "any -> Startable::stop",
            "block -> Motor::boost",
            "block -> Pump::flowAt:",
            "build -> Base::initWithName:",
            "build -> Motor::start",
            "cast -> Motor::boost",
            "loop -> Pump::flowAt:",
            "read -> Motor::pumpNamed:at:",
            "read -> Pump::flowAt:",
            "run -> Motor::startWithSpeed:",
            "set -> Motor::speed",
            "shared -> Base::shared",
            "shared -> Motor::boost",
            "unknown -> Pump::flowAt:",
            "within -> helper",
        ]
    );
}

#[test]
fn types_extend_and_implement_what_their_headers_say() {
    let of = |rel_type| edges("=== Empty.h\n@interface Empty : Motor\n@end\n", rel_type);
    assert_eq!(
        of(&RelationshipType::Extends),
        ["Empty -> Motor", "Motor -> Base", "Pump -> Base"]
    );
    assert_eq!(of(&RelationshipType::Implements), ["Motor -> Startable"]);
}

#[test]
fn objective_cpp_calls_both_its_languages() {
    let files = r#"
=== engine.hpp
namespace eng { class Engine { public: int run(int speed); static Engine *make(); }; }
=== Bridge.h
#include "engine.hpp"
#import "Motor.h"
@interface Bridge : NSObject
- (int)go:(eng::Engine *)engine;
- (std::vector<Motor *>)motors;
@end
=== Bridge.mm
#import "Bridge.h"
namespace {
class Holder {
public:
    void start() { [motor boost]; this->stop(); }
    void stop() {}
private:
    Motor *motor;
};
}
@implementation Bridge {
    eng::Engine *_engine;
    Holder _holder;
}
- (int)go:(eng::Engine *)engine {
    _holder.start();
    auto twice = [&](Motor *m) { [m startWithSpeed:_engine->run(2)]; };
    twice(nil);
    Holder other([[Motor alloc] initWithName:@"a"]);
    return engine->run([self go:eng::Engine::make()]);
}
- (std::vector<Motor *>)motors { return {}; }
@end
"#;
    assert_eq!(
        calls(files),
        [
            "Bridge::go: -> Base::initWithName:",
            "Bridge::go: -> Bridge::go:",
            "Bridge::go: -> Holder",
            "Bridge::go: -> Holder::start",
            "Bridge::go: -> Motor::startWithSpeed:",
            "Bridge::go: -> eng::Engine::make",
            "Bridge::go: -> eng::Engine::run",
            "Holder::start -> Holder::stop",
            "Holder::start -> Motor::boost",
        ]
    );
}

#[test]
fn members_read_and_selectors_handed_over_are_references() {
    let files = r#"
=== View.m
#import "Motor.h"
@interface View : NSObject
@property (nonatomic) Motor *motor;
- (Pump *)main;
@end
@implementation View
- (void)setup {
    [self.button addTarget:self action:@selector(tap:) forControlEvents:1];
    self.motor.speed = 3;
    CGRect frame = self.frame;
    frame.size.width = 1;
}
- (void)tap:(id)sender { [self.main flowAt:1]; }
- (Pump *)main { return nil; }
@end
"#;
    let of_setup = |rel_type| {
        let mut edges = edges(files, rel_type);
        edges.retain(|edge| edge.starts_with("View::"));
        edges
    };
    assert_eq!(
        of_setup(&RelationshipType::References),
        [
            "View::main -> Pump",
            "View::main -> Pump",
            "View::motor -> Motor",
            "View::setup -> Motor::speed",
            "View::setup -> View::motor",
            "View::setup -> View::tap:",
        ]
    );
    assert_eq!(
        of_setup(&RelationshipType::Calls),
        ["View::tap: -> Pump::flowAt:", "View::tap: -> View::main"]
    );
}

#[test]
fn a_category_of_a_library_class_gives_it_methods() {
    let files = r#"
=== NSString+Path.h
@interface NSString (Path)
- (NSString *)trimmed;
@end
=== Text.m
@implementation Text
- (void)go:(NSString *)name { [[name trimmed] length]; [name trimmed]; [name uppercaseString]; }
@end
"#;
    assert_eq!(calls(files), ["Text::go: -> NSString::trimmed"]);
}

/// Issue #257: `on` and `off` differ by the room their names leave.
#[test]
fn a_method_with_a_short_name_is_called() {
    let files = r#"
=== Lamp.h
@protocol Lamp
- (void)on;
- (BOOL)ok;
- (instancetype)me;
- (void)off;
@end
=== Bulb.h
@interface Bulb : NSObject
+ (nullable instancetype)my;
- (void)off;
@end
=== Bulb.m
@implementation Bulb
- (CGFloat)x { return [self dx]; }
- (CGFloat)dx{ return 1; }
- y { return [self x]; }
@end
=== use.m
#import "Lamp.h"
void light(id<Lamp> l) { [l on]; }
void check(id<Lamp> l) { [l ok]; [[l me] off]; }
void own(void) { [[Bulb my] off]; }
"#;
    assert_eq!(
        calls(files),
        [
            "Bulb::x -> Bulb::dx",
            "Bulb::y -> Bulb::x",
            "check -> Lamp::me",
            "check -> Lamp::off",
            "check -> Lamp::ok",
            "light -> Lamp::on",
            "own -> Bulb::my",
            "own -> Bulb::off",
        ]
    );
}

/// Issue #259: the methods after a block each branch of a conditional opens.
#[test]
fn methods_after_a_conditional_block_are_read() {
    let files = r#"
=== View.m
@implementation View
#if TARGET_OS_IPHONE
- (void)draw:(int)a {
#else
- (void)draw:(float)a {
#endif
#if TARGET_OS_IPHONE
    if (a > 1) {
#else
    if (a > 2) {
#endif
        [self paint:^{
#if TARGET_OS_IPHONE
            if (a) {
#else
            if (!a) {
#endif
                [self clean];
            }
        }];
    }
}
- (void)paint:(id)then { [self clean]; }
- (void)clean {}
@end
"#;
    assert_eq!(
        calls(files),
        [
            "View::draw: -> View::clean",
            "View::draw: -> View::paint:",
            "View::paint: -> View::clean",
        ]
    );
}

/// Issue #260: each name of a `@property` is one.
#[test]
fn a_declaration_of_several_properties_declares_each() {
    let files = r#"
=== Panel.h
@interface Panel : NSObject
@property int width, height;
@property (strong) Pump *first, *second;
@property (copy) void (^done)(int), (^failed)(Pump *);
@end
=== use.m
#import "Panel.h"
void size(Panel *p) { [p setHeight:[p width]]; }
void pump(Panel *p) { [p.second flowAt:1]; [[p first] flowAt:2]; }
void end(Panel *p) { [p failed]; }
"#;
    assert_eq!(
        calls(files),
        [
            "end -> Panel::failed",
            "pump -> Panel::first",
            "pump -> Pump::flowAt:",
            "size -> Panel::height",
            "size -> Panel::width",
        ]
    );
    assert_eq!(
        edges(files, &RelationshipType::References)
            .into_iter()
            .filter(|edge| edge.contains("Panel::"))
            .collect::<Vec<_>>(),
        [
            "Panel::failed -> Pump",
            "Panel::first -> Pump",
            "Panel::second -> Pump",
            "pump -> Panel::second",
        ]
    );
}

#[test]
fn a_file_of_matlab_declares_nothing() {
    let files = r#"
=== plot.m
% @interface Motor
function y = plot(x)
  h = @(a) a' + [x y];
  y = start(h);
end
function start(h)
end
"#;
    assert!(calls(files).is_empty());
}
